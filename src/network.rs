use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::net::UdpSocket;
use tokio::sync::mpsc as tokio_mpsc;
use std::sync::mpsc as std_mpsc;

/// AWS signaling sunucusu (hole-punch koordinatörü)
const AWS_SIGNALING_SERVER: &str = "52.59.232.233:5555";

/// Agresif hole punching: her bağlantı girişiminde gönderilecek HELLO paketi sayısı.
/// 30 paket × 200ms = 6 saniyelik deneme penceresi.
/// Public + local adrese eş zamanlı punch yapılır.
const HOLE_PUNCH_ATTEMPTS: u32 = 30;

/// Her HELLO paketi arasındaki süre (milisaniye)
const HOLE_PUNCH_INTERVAL_MS: u64 = 200;

/// Signaling yanıtı (HOST_INFO) için maksimum bekleme süresi.
const SIGNALING_TIMEOUT_SECS: u64 = 12;

/// İstemci hareketsizlik zaman aşımı.
const CLIENT_TIMEOUT_SECS: u64 = 10;

// ── Uygulama Komutları ─────────────────────────────────────────────────────────

pub enum AppCommand {
    Host {
        port: String,
        nick: String,
        rx_mic: tokio_mpsc::UnboundedReceiver<Vec<u8>>,
        tx_speaker: std_mpsc::Sender<Vec<u8>>,
    },
    Join {
        addr: String,
        nick: String,
        rx_mic: tokio_mpsc::UnboundedReceiver<Vec<u8>>,
        tx_speaker: std_mpsc::Sender<Vec<u8>>,
    },
    Mute(bool),
    Disconnect,
}

// ── İstemci Bilgisi ────────────────────────────────────────────────────────────

struct ClientInfo {
    last_seen: Instant,
    is_muted: bool,
    nick: String,
}

// ── Yardımcı: Yerel IP Tespiti ─────────────────────────────────────────────────

/// Cihazın yerel ağ (LAN) IP adresini tespit eder.
/// 8.8.8.8 yönlendirme hilesi: gerçek I/O yapmaz, sadece routing tablosuna bakar.
/// Başarısız olursa None döner (kablosuz bağlı değil, VPN vs.).
fn get_local_ip() -> Option<std::net::IpAddr> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("8.8.8.8:80").ok()?;
    Some(socket.local_addr().ok()?.ip())
}

// ── Ana Ağ Döngüsü ─────────────────────────────────────────────────────────────

pub async fn run_network_loop(
    mut rx_cmd: tokio_mpsc::UnboundedReceiver<AppCommand>,
    shared_participants: Arc<Mutex<Vec<String>>>,
    public_ip_store: Arc<Mutex<String>>,
) {
    let mut socket: Option<UdpSocket> = None;
    let mut clients: HashMap<SocketAddr, ClientInfo> = HashMap::new();
    let mut is_host = false;
    let mut target_peer: Option<SocketAddr> = None;
    let mut current_room_id: Option<String> = None;
    let mut buf = [0u8; 4096];
    let mut local_muted = false;
    let mut local_nick = String::from("Misafir");
    // HELLO karşılıklı alındı mı? (bağlantı doğrulandı mı?)
    let mut peer_confirmed = false;

    let mut rx_mic_opt: Option<tokio_mpsc::UnboundedReceiver<Vec<u8>>> = None;
    let mut tx_speaker_opt: Option<std_mpsc::Sender<Vec<u8>>> = None;

    // ── Agresif Hole Punching ──────────────────────────────────────────────────
    // Public ve local adrese eş zamanlı punch yapılır. İlk cevap veren kazanır.
    let mut punch_targets: Vec<SocketAddr> = Vec::new();
    let mut punch_remaining: u32 = 0;
    let mut punch_interval = tokio::time::interval(Duration::from_millis(HOLE_PUNCH_INTERVAL_MS));
    punch_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    // ── Signaling Timeout ──────────────────────────────────────────────────────
    let mut signaling_deadline: Option<Instant> = None;

    // ── Periyodik Zamanlayıcılar ───────────────────────────────────────────────
    let mut cleanup_interval = tokio::time::interval(Duration::from_secs(2));
    let mut heartbeat_interval = tokio::time::interval(Duration::from_secs(1));
    let mut signaling_register_interval = tokio::time::interval(Duration::from_secs(10));
    let mut timeout_check_interval = tokio::time::interval(Duration::from_secs(1));

    loop {
        tokio::select! {

            // ── Uygulama Komutları ─────────────────────────────────────────────
            cmd_opt = rx_cmd.recv() => {
                if let Some(cmd) = cmd_opt {
                    match cmd {
                        AppCommand::Host { port, nick, rx_mic, tx_speaker } => {
                            local_nick = nick.clone();
                            match UdpSocket::bind("0.0.0.0:0").await {
                                Ok(s) => {
                                    // Yerel IP ve portu al → sunucuya bildir (LAN bağlantısı için)
                                    let local_port = s.local_addr().map(|a| a.port()).unwrap_or(0);
                                    let reg_msg = if let Some(local_ip) = get_local_ip() {
                                        format!("REGISTER:{}|{}:{}", port, local_ip, local_port)
                                    } else {
                                        format!("REGISTER:{}", port)
                                    };

                                    match s.send_to(reg_msg.as_bytes(), AWS_SIGNALING_SERVER).await {
                                        Ok(_) => {
                                            current_room_id = Some(port.clone());
                                            socket = Some(s);
                                            is_host = true;
                                            peer_confirmed = false;
                                            clients.clear();
                                            target_peer = None;
                                            punch_targets.clear();
                                            punch_remaining = 0;
                                            signaling_deadline = None;
                                            rx_mic_opt = Some(rx_mic);
                                            tx_speaker_opt = Some(tx_speaker);
                                            *shared_participants.lock().unwrap() =
                                                vec![self_display(&local_nick, local_muted)];
                                            *public_ip_store.lock().unwrap() =
                                                format!("✅ Oda açıldı: {}", port);
                                        }
                                        Err(e) => {
                                            *public_ip_store.lock().unwrap() =
                                                format!("❌ Sunucuya ulaşılamadı: {}", e);
                                        }
                                    }
                                }
                                Err(e) => {
                                    *public_ip_store.lock().unwrap() =
                                        format!("❌ Socket oluşturulamadı: {}", e);
                                }
                            }
                        }

                        AppCommand::Join { addr, nick, rx_mic, tx_speaker } => {
                            local_nick = nick.clone();
                            match UdpSocket::bind("0.0.0.0:0").await {
                                Ok(s) => {
                                    // Yerel IP ve portu al → sunucuya bildir (host'un LAN punch'ı için)
                                    let local_port = s.local_addr().map(|a| a.port()).unwrap_or(0);
                                    let query_msg = if let Some(local_ip) = get_local_ip() {
                                        format!("QUERY:{}|{}:{}", addr, local_ip, local_port)
                                    } else {
                                        format!("QUERY:{}", addr)
                                    };

                                    match s.send_to(query_msg.as_bytes(), AWS_SIGNALING_SERVER).await {
                                        Ok(_) => {
                                            signaling_deadline = Some(
                                                Instant::now() + Duration::from_secs(SIGNALING_TIMEOUT_SECS)
                                            );
                                            current_room_id = None;
                                            socket = Some(s);
                                            is_host = false;
                                            target_peer = None;
                                            peer_confirmed = false;
                                            punch_targets.clear();
                                            punch_remaining = 0;
                                            rx_mic_opt = Some(rx_mic);
                                            tx_speaker_opt = Some(tx_speaker);
                                            *shared_participants.lock().unwrap() =
                                                vec![self_display(&local_nick, local_muted)];
                                            *public_ip_store.lock().unwrap() =
                                                "🔍 Oda aranıyor...".to_string();
                                        }
                                        Err(e) => {
                                            *public_ip_store.lock().unwrap() =
                                                format!("❌ Sunucuya ulaşılamadı: {}", e);
                                        }
                                    }
                                }
                                Err(e) => {
                                    *public_ip_store.lock().unwrap() =
                                        format!("❌ Socket oluşturulamadı: {}", e);
                                }
                            }
                        }

                        AppCommand::Mute(muted) => {
                            local_muted = muted;
                            update_self_display(&shared_participants, &local_nick, local_muted);
                            if is_host {
                                if let Some(s) = socket.as_ref() {
                                    broadcast_list(s, &clients, &shared_participants, local_muted, &local_nick).await;
                                }
                            } else if let Some(peer) = target_peer {
                                if let Some(s) = socket.as_ref() {
                                    // Yeni format: MUTE:<nick>:<bool>
                                    let msg = format!("MUTE:{}:{}", local_nick, local_muted);
                                    let _ = s.send_to(msg.as_bytes(), peer).await;
                                }
                            }
                        }

                        AppCommand::Disconnect => {
                            socket = None;
                            clients.clear();
                            is_host = false;
                            target_peer = None;
                            peer_confirmed = false;
                            punch_targets.clear();
                            punch_remaining = 0;
                            current_room_id = None;
                            signaling_deadline = None;
                            rx_mic_opt = None;
                            tx_speaker_opt = None;
                            shared_participants.lock().unwrap().clear();
                            *public_ip_store.lock().unwrap() = String::new();
                        }
                    }
                } else {
                    break;
                }
            }

            // ── Agresif Hole Punching ──────────────────────────────────────────
            //
            // Her 200ms'de bir TÜM hedef adreslere (public + local) eş zamanlı HELLO gönderir.
            // İlk HELLO'ya cevap veren adres target_peer olarak seçilir.
            //
            // Avantaj:
            //   - Aynı ağ (LAN): local addr üzerinden doğrudan bağlantı (hairpin NAT bypass)
            //   - Farklı ağ    : public addr üzerinden UDP hole punch
            //   - Her ikisi de denenir — hangisi önce cevap verirse o kullanılır.
            _ = punch_interval.tick(), if punch_remaining > 0 && !punch_targets.is_empty() && socket.is_some() => {
                if let Some(s) = socket.as_ref() {
                    let hello_msg = format!("HELLO:{}", local_nick);
                    for &pt in &punch_targets {
                        let _ = s.send_to(hello_msg.as_bytes(), pt).await;
                    }
                }
                punch_remaining = punch_remaining.saturating_sub(1);
                if punch_remaining == 0 {
                    punch_targets.clear();
                    // İstemci: tüm denemeler bitti, hâlâ onay yok?
                    if !is_host && !peer_confirmed && target_peer.is_some() {
                        let ok = public_ip_store.lock().unwrap().starts_with('✅');
                        if !ok {
                            *public_ip_store.lock().unwrap() =
                                "⚠️ Bağlantı güçlüğü: NAT engeli tespit edildi. \
                                 Carrier-Grade NAT (CG-NAT) altındaysanız ISP'den \
                                 port yönlendirme veya IPv6 talep edin.".to_string();
                        }
                    }
                }
            }

            // ── Mikrofon Verisi Gönder ─────────────────────────────────────────
            opus_opt = async {
                if let Some(rx) = rx_mic_opt.as_mut() {
                    rx.recv().await
                } else {
                    std::future::pending().await
                }
            } => {
                if let Some(opus_packet) = opus_opt {
                    if let Some(s) = socket.as_ref() {
                        if is_host {
                            for (client_addr, _) in &clients {
                                let _ = s.send_to(&opus_packet, client_addr).await;
                            }
                        } else if let Some(peer) = target_peer {
                            let _ = s.send_to(&opus_packet, peer).await;
                        }
                    }
                }
            }

            // ── UDP Paket Al ───────────────────────────────────────────────────
            result = async {
                socket.as_ref().unwrap().recv_from(&mut buf).await
            }, if socket.is_some() => {
                if let Ok((len, addr)) = result {
                    let msg_str = String::from_utf8_lossy(&buf[..len]);

                    if addr.to_string() == AWS_SIGNALING_SERVER {
                        // ── Signaling Sunucusu Mesajı ──────────────────────────

                        if msg_str.starts_with("HOST_INFO:") {
                            // Yeni format: HOST_INFO:<public_addr>|<local_addr>
                            // Eski format: HOST_INFO:<public_addr>
                            signaling_deadline = None;
                            let info_str = msg_str.trim_start_matches("HOST_INFO:").trim();
                            let (public_str, local_opt) = split_addr_at_pipe(info_str);

                            if let Ok(pub_addr) = public_str.parse::<SocketAddr>() {
                                target_peer = Some(pub_addr);
                                peer_confirmed = false;
                                punch_targets.clear();
                                punch_targets.push(pub_addr);

                                // Local adres varsa ve public'ten farklıysa ekle
                                // → Aynı LAN'daysa bu direkt bağlantıyı sağlar
                                if let Some(local_str) = local_opt {
                                    if let Ok(local_addr) = local_str.parse::<SocketAddr>() {
                                        if local_addr != pub_addr {
                                            punch_targets.push(local_addr);
                                        }
                                    }
                                }

                                punch_remaining = HOLE_PUNCH_ATTEMPTS;
                                let target_count = punch_targets.len();
                                *public_ip_store.lock().unwrap() = if target_count > 1 {
                                    "🔗 Bağlantı kuruluyor (LAN + internet deneniyor)...".to_string()
                                } else {
                                    "🔗 Bağlantı kuruluyor...".to_string()
                                };

                                // Mikrofon durumunu hemen gönder (public adrese)
                                if let Some(s) = socket.as_ref() {
                                    let mute_msg = format!("MUTE:{}:{}", local_nick, local_muted);
                                    let _ = s.send_to(mute_msg.as_bytes(), pub_addr).await;
                                }
                            }
                        } else if msg_str.starts_with("CLIENT_INFO:") {
                            // Yeni format: CLIENT_INFO:<public_addr>|<local_addr>
                            // Eski format: CLIENT_INFO:<public_addr>
                            let info_str = msg_str.trim_start_matches("CLIENT_INFO:").trim();
                            let (public_str, local_opt) = split_addr_at_pipe(info_str);

                            if let Ok(pub_addr) = public_str.parse::<SocketAddr>() {
                                // Her iki adrese de punch yap (public + local)
                                punch_targets.clear();
                                punch_targets.push(pub_addr);

                                if let Some(local_str) = local_opt {
                                    if let Ok(local_addr) = local_str.parse::<SocketAddr>() {
                                        if local_addr != pub_addr {
                                            punch_targets.push(local_addr);
                                        }
                                    }
                                }

                                punch_remaining = HOLE_PUNCH_ATTEMPTS;
                            }
                        }
                        // else: bilinmeyen sunucu mesajı → yoksay
                    } else {
                        // ── Peer Mesajı ────────────────────────────────────────
                        let is_hello = msg_str.starts_with("HELLO");
                        let is_ping  = len == 4 && &buf[..4] == b"PING";
                        let is_list  = msg_str.starts_with("LIST:");
                        let is_mute  = msg_str.starts_with("MUTE:");

                        if is_host {
                            // ── Host Tarafı ─────────────────────────────────────
                            if is_hello {
                                let nick = extract_hello_nick(&msg_str);
                                let is_new = !clients.contains_key(&addr);
                                let nick_updated;
                                if let Some(info) = clients.get_mut(&addr) {
                                    nick_updated = info.nick != nick && nick != "Misafir";
                                    info.last_seen = Instant::now();
                                    if nick_updated { info.nick = nick; }
                                } else {
                                    clients.insert(addr, ClientInfo {
                                        last_seen: Instant::now(),
                                        is_muted: false,
                                        nick,
                                    });
                                    nick_updated = false;
                                }
                                if is_new || nick_updated {
                                    if let Some(s) = socket.as_ref() {
                                        broadcast_list(
                                            s, &clients, &shared_participants,
                                            local_muted, &local_nick
                                        ).await;
                                    }
                                }
                                // HELLO ile karşılık ver (hole punch doğrulaması)
                                if let Some(s) = socket.as_ref() {
                                    let reply = format!("HELLO:{}", local_nick);
                                    let _ = s.send_to(reply.as_bytes(), addr).await;
                                }
                            } else if is_ping {
                                if let Some(info) = clients.get_mut(&addr) {
                                    info.last_seen = Instant::now();
                                } else {
                                    clients.insert(addr, ClientInfo {
                                        last_seen: Instant::now(),
                                        is_muted: false,
                                        nick: "Misafir".to_string(),
                                    });
                                }
                            } else if is_mute {
                                let rest = &msg_str["MUTE:".len()..];
                                let (mute_val, nick_from_msg) = parse_mute_message(rest);
                                let needs_broadcast =
                                    if let Some(info) = clients.get_mut(&addr) {
                                        info.last_seen = Instant::now();
                                        if info.nick == "Misafir" || info.nick.is_empty() {
                                            info.nick = nick_from_msg.to_string();
                                        }
                                        let changed = info.is_muted != mute_val;
                                        info.is_muted = mute_val;
                                        changed
                                    } else {
                                        clients.insert(addr, ClientInfo {
                                            last_seen: Instant::now(),
                                            is_muted: mute_val,
                                            nick: nick_from_msg.to_string(),
                                        });
                                        true
                                    };
                                if needs_broadcast {
                                    if let Some(s) = socket.as_ref() {
                                        broadcast_list(
                                            s, &clients, &shared_participants,
                                            local_muted, &local_nick
                                        ).await;
                                    }
                                }
                            } else if !is_list {
                                // Ses verisi: güncelle ve diğer istemcilere relay et
                                if let Some(info) = clients.get_mut(&addr) {
                                    info.last_seen = Instant::now();
                                }
                                if let Some(s) = socket.as_ref() {
                                    for (client_addr, _) in &clients {
                                        if *client_addr != addr {
                                            let _ = s.send_to(&buf[..len], client_addr).await;
                                        }
                                    }
                                }
                                if let Some(tx) = &tx_speaker_opt {
                                    let _ = tx.send(buf[..len].to_vec());
                                }
                            }
                        } else {
                            // ── İstemci Tarafı ─────────────────────────────────
                            if is_hello {
                                // Host'tan HELLO: hole punch başarılı!
                                // `addr` = hangi IP'den geldi? → İşte O'nu kullan (local veya public).
                                // Bu sayede en hızlı/doğrudan yol otomatik seçilir.
                                let host_nick = extract_hello_nick(&msg_str);
                                target_peer = Some(addr); // Gerçek çalışan adresi kaydet
                                peer_confirmed = true;
                                punch_remaining = 0;
                                punch_targets.clear();
                                signaling_deadline = None;
                                let path = if is_local_ip(addr.ip()) {
                                    "LAN — direkt bağlantı"
                                } else {
                                    "internet"
                                };
                                *public_ip_store.lock().unwrap() =
                                    format!("✅ Bağlandı  ({})  via {}", host_nick, path);
                            } else if is_list {
                                let list_content = &msg_str["LIST:".len()..];
                                parse_list_message(
                                    list_content, &shared_participants,
                                    &local_nick, local_muted
                                );
                            } else if is_ping {
                                // Heartbeat — bir şey yapmaya gerek yok
                            } else if !is_mute {
                                // Ses verisi
                                if let Some(tx) = &tx_speaker_opt {
                                    let _ = tx.send(buf[..len].to_vec());
                                }
                            }
                        }
                    }
                }
            }

            // ── Host: Signaling Sunucusuna Yeniden Kayıt ──────────────────────
            _ = signaling_register_interval.tick(), if is_host && socket.is_some() => {
                if let (Some(ref room_id), Some(s)) = (current_room_id.as_ref(), socket.as_ref()) {
                    // Yeniden kayıtta da local IP'yi gönder
                    let local_port = s.local_addr().map(|a| a.port()).unwrap_or(0);
                    let reg_msg = if let Some(local_ip) = get_local_ip() {
                        format!("REGISTER:{}|{}:{}", room_id, local_ip, local_port)
                    } else {
                        format!("REGISTER:{}", room_id)
                    };
                    let _ = s.send_to(reg_msg.as_bytes(), AWS_SIGNALING_SERVER).await;
                }
            }

            // ── Host: Bağlantısı Kesilen İstemcileri Temizle ──────────────────
            _ = cleanup_interval.tick(), if is_host && socket.is_some() => {
                let now = Instant::now();
                let before = clients.len();
                clients.retain(|_, info| {
                    now.duration_since(info.last_seen) < Duration::from_secs(CLIENT_TIMEOUT_SECS)
                });
                if clients.len() != before {
                    if let Some(s) = socket.as_ref() {
                        broadcast_list(
                            s, &clients, &shared_participants,
                            local_muted, &local_nick
                        ).await;
                    }
                }
            }

            // ── Heartbeat (PING) ───────────────────────────────────────────────
            _ = heartbeat_interval.tick(), if socket.is_some() => {
                if is_host {
                    if let Some(s) = socket.as_ref() {
                        for (client_addr, _) in &clients {
                            let _ = s.send_to(b"PING", client_addr).await;
                        }
                    }
                } else if let Some(peer) = target_peer {
                    if let Some(s) = socket.as_ref() {
                        let _ = s.send_to(b"PING", peer).await;
                    }
                }
            }

            // ── Signaling Timeout Kontrolü ─────────────────────────────────────
            _ = timeout_check_interval.tick() => {
                if let Some(deadline) = signaling_deadline {
                    if Instant::now() > deadline {
                        signaling_deadline = None;
                        *public_ip_store.lock().unwrap() =
                            "❌ Oda bulunamadı veya bağlantı zaman aşımı. \
                             Oda adını ve internet bağlantısını kontrol edin.".to_string();
                    }
                }
            }
        }
    }
}

// ── Yardımcı Fonksiyonlar ──────────────────────────────────────────────────────

/// "(Sen) Nick" veya "(Sen) Nick — Mikrofon Kapalı" formatında kendi girdiyi oluşturur.
fn self_display(nick: &str, muted: bool) -> String {
    if muted {
        format!("(Sen) {} — Mikrofon Kapalı", nick)
    } else {
        format!("(Sen) {}", nick)
    }
}

/// Shared participants listesindeki ilk "(Sen)" girdiyi günceller.
fn update_self_display(shared: &Arc<Mutex<Vec<String>>>, nick: &str, muted: bool) {
    let display = self_display(nick, muted);
    let mut parts = shared.lock().unwrap();
    if let Some(first) = parts.first_mut() {
        if first.starts_with("(Sen)") {
            *first = display;
        }
    }
}

/// "HELLO:<nick>" mesajından nick'i çıkarır.
fn extract_hello_nick(msg: &str) -> String {
    if let Some(stripped) = msg.strip_prefix("HELLO:") {
        let nick = stripped.trim();
        if !nick.is_empty() { return nick.to_string(); }
    }
    "Misafir".to_string()
}

/// "MUTE:<nick>:<bool>" veya eski format "MUTE:<bool>" mesajını parse eder.
fn parse_mute_message(rest: &str) -> (bool, &str) {
    if let Some(pos) = rest.rfind(':') {
        let maybe_bool = rest[pos + 1..].trim();
        if let Ok(val) = maybe_bool.parse::<bool>() {
            return (val, rest[..pos].trim());
        }
    }
    (rest.trim().parse::<bool>().unwrap_or(false), "Misafir")
}

/// Signaling mesajlarındaki "<public>|<local>" formatını parse eder.
/// Pipe yoksa local = None döner.
fn split_addr_at_pipe(s: &str) -> (&str, Option<&str>) {
    if let Some(pos) = s.find('|') {
        (&s[..pos], Some(&s[pos + 1..]))
    } else {
        (s, None)
    }
}

/// IP adresinin yerel ağ (RFC1918 / link-local) adresi olup olmadığını kontrol eder.
fn is_local_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            v4.is_private() || v4.is_link_local() || v4.is_loopback()
        }
        std::net::IpAddr::V6(v6) => v6.is_loopback(),
    }
}

/// Host'tan gelen LIST mesajını parse eder ve shared_participants'ı günceller.
///
/// Yeni format: `LIST:<host_muted>:<host_nick>|<ip:port:nick:muted,...>`
/// Eski format (backward compat): `LIST:<host_muted>:<ip:port:muted,...>`
fn parse_list_message(
    list_content: &str,
    shared: &Arc<Mutex<Vec<String>>>,
    local_nick: &str,
    local_muted: bool,
) {
    let mut parsed: Vec<String> = Vec::new();

    if let Some(pipe_pos) = list_content.find('|') {
        // ── Yeni Format ───────────────────────────────────────────────────────
        let meta = &list_content[..pipe_pos];
        let clients_str = &list_content[pipe_pos + 1..];

        let meta_parts: Vec<&str> = meta.splitn(2, ':').collect();
        let host_muted: bool = meta_parts.first().and_then(|s| s.parse().ok()).unwrap_or(false);
        let host_nick = meta_parts.get(1).copied().unwrap_or("Host");

        parsed.push(if host_muted {
            format!("Oda Sahibi {} — Mikrofon Kapalı", host_nick)
        } else {
            format!("Oda Sahibi {}", host_nick)
        });

        for entry in clients_str.split(',') {
            if entry.is_empty() { continue; }
            // Format: <ip>:<port>:<nick>:<muted>
            let parts: Vec<&str> = entry.split(':').collect();
            if parts.len() >= 4 {
                let nick = parts[2];
                if nick == local_nick { continue; } // Kendini listede gösterme
                let is_muted: bool = parts[3].parse().unwrap_or(false);
                parsed.push(if is_muted {
                    format!("{} — Mikrofon Kapalı", nick)
                } else {
                    nick.to_string()
                });
            } else if parts.len() >= 2 {
                let is_muted: bool = parts.last().and_then(|s| s.parse().ok()).unwrap_or(false);
                let addr_str = parts[..parts.len() - 1].join(":");
                parsed.push(if is_muted { format!("{} — Mikrofon Kapalı", addr_str) } else { addr_str });
            }
        }
    } else {
        // ── Eski Format (Backward Compat) ─────────────────────────────────────
        let parts: Vec<&str> = list_content.splitn(2, ':').collect();
        if parts.len() == 2 {
            let host_muted: bool = parts[0].parse().unwrap_or(false);
            parsed.push(if host_muted {
                "Oda Sahibi (Host) — Mikrofon Kapalı".to_string()
            } else {
                "Oda Sahibi (Host)".to_string()
            });
            for entry in parts[1].split(',') {
                if entry.is_empty() { continue; }
                let sub: Vec<&str> = entry.rsplitn(2, ':').collect();
                if sub.len() == 2 {
                    let is_muted: bool = sub[0].parse().unwrap_or(false);
                    parsed.push(if is_muted {
                        format!("{} — Mikrofon Kapalı", sub[1])
                    } else {
                        sub[1].to_string()
                    });
                }
            }
        }
    }

    // Kendi girdiyi üste koy
    let self_entry = self_display(local_nick, local_muted);
    let mut final_list = vec![self_entry];
    final_list.extend(parsed);
    *shared.lock().unwrap() = final_list;
}

/// Tüm istemcilere güncel katılımcı listesini yayınlar.
///
/// Protokol: `LIST:<host_muted>:<host_nick>|<ip:port:nick:muted,...>`
async fn broadcast_list(
    socket: &UdpSocket,
    clients: &HashMap<SocketAddr, ClientInfo>,
    shared: &Arc<Mutex<Vec<String>>>,
    host_muted: bool,
    host_nick: &str,
) {
    let mut display: Vec<String> = vec![self_display(host_nick, host_muted)];
    let mut entries: Vec<String> = Vec::new();

    for (addr, info) in clients {
        display.push(if info.is_muted {
            format!("{} — Mikrofon Kapalı", info.nick)
        } else {
            info.nick.clone()
        });
        entries.push(format!("{}:{}:{}", addr, info.nick, info.is_muted));
    }

    *shared.lock().unwrap() = display;

    let msg = format!("LIST:{}:{}|{}", host_muted, host_nick, entries.join(","));
    for addr in clients.keys() {
        let _ = socket.send_to(msg.as_bytes(), addr).await;
    }
}