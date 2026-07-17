use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::net::UdpSocket;
use tokio::sync::mpsc as tokio_mpsc;
use std::sync::mpsc as std_mpsc;

/// AWS signaling sunucusu (hole-punch koordinatörü).
/// Adres kaynak kodda değil, derleme zamanında `.env` dosyasından okunur.
/// Build script (`build.rs`) bu değeri `cargo:rustc-env` olarak iletir.
const AWS_SIGNALING_SERVER: &str = env!("SIGNALING_SERVER");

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

// ── Yardımcı: Dual-stack Socket & Yerel IP Tespiti ───────────────────────────────

/// UDP soketi bağlar.
///
/// Windows'ta IPv6 dual-stack soketi ile IPv4 adresine `send_to` yapılamıyor
/// (os error 10014). Bu yüzden IPv4 soketi kullanıyoruz.
/// IPv6 yerel adresler `get_local_ip_v6()` ile tespit edilip signaling sunucusuna
/// raporlanır; karşı taraf IPv6 adresi dönerse `send_to` ile denenir (sessizce başarısız olursa IPv4 devam eder).
async fn bind_dual_stack() -> std::io::Result<UdpSocket> {
    UdpSocket::bind("0.0.0.0:0").await
}

/// IPv4 yerel adres (routing hilesi — gerçek I/O yok).
fn get_local_ip_v4() -> Option<std::net::IpAddr> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("8.8.8.8:80").ok()?;
    Some(s.local_addr().ok()?.ip())
}

/// IPv6 yerel adresini tespit eder.
/// Önce internet yönlendirmesini test eder, başarısız olursa yerel ağ adaptörlerindeki
/// ilk geçerli IPv6 adresini (link-local veya global) döner.
fn get_local_ip_v6() -> Option<std::net::IpAddr> {
    // 1. Yol: Genel internet çıkışını dene (Routing tablosu)
    if let Ok(s) = std::net::UdpSocket::bind("[::]:0") {
        if s.connect("[2001:4860:4860::8888]:80").is_ok() {
            if let Ok(addr) = s.local_addr() {
                let ip = addr.ip();
                if !ip.is_loopback() {
                    return Some(ip);
                }
            }
        }
    }

    // 2. Yol: Bilgisayardaki tüm ağ arayüzlerini tarayarak geçerli bir IPv6 adresi bul (Fallback)
    // std::net üzerinden doğrudan listelenemediği için geçici bir UDP soketinin bağlanma tablosuyla test edilir.
    if let Ok(s) = std::net::UdpSocket::bind("[::]:0") {
        // Link-local multicast grubunu hedefleyerek yerel arayüz adresini çekmeye çalış
        if s.connect("[ff02::1]:80").is_ok() {
            if let Ok(addr) = s.local_addr() {
                let ip = addr.ip();
                if !ip.is_loopback() && (ip.is_ipv6() && !ip.is_multicast()) {
                    return Some(ip);
                }
            }
        }
    }
    None
}

/// Hem IPv4 hem IPv6 yerel adreslerini `ip:port` (ya da `[ipv6]:port`) olarak döndürür.
/// Signaling sunucusuna `;` ile birleştirilmiş olarak gönderilir.
fn get_local_addrs(port: u16) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(v4) = get_local_ip_v4() {
        parts.push(format!("{}:{}", v4, port));
    }
    if let Some(v6) = get_local_ip_v6() {
        parts.push(format!("[{}]:{}", v6, port));
    }
    parts.join(";")
}

/// `"addr1;addr2;addr3"` → Vec<SocketAddr> (parse edilemeyen atlanır, pub_addr ile aynı olanlar da)
fn parse_addr_list(s: &str, exclude: SocketAddr) -> Vec<SocketAddr> {
    s.split(';')
        .filter_map(|part| part.trim().parse::<SocketAddr>().ok())
        .filter(|&a| a != exclude)
        .collect()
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
                            match bind_dual_stack().await {
                                Ok(s) => {
                                    // Yerel IP'leri topla (IPv4 + IPv6) → sunucuya bildir
                                    let local_port = s.local_addr().map(|a| a.port()).unwrap_or(0);
                                    let local_addrs = get_local_addrs(local_port);
                                    let reg_msg = if local_addrs.is_empty() {
                                        format!("REGISTER:{}", port)
                                    } else {
                                        format!("REGISTER:{}|{}", port, local_addrs)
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
                                            *public_ip_store.lock().unwrap() = if local_addrs.is_empty() {
                                                format!("✅ Oda açıldı: {}", port)
                                            } else {
                                                format!("✅ Oda açıldı: {}  -  Local: {}", port, local_addrs.replace(';', " · "))
                                            };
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
                            match bind_dual_stack().await {
                                Ok(s) => {
                                    // Yerel IP'leri topla (IPv4 + IPv6) → sunucuya bildir
                                    let local_port = s.local_addr().map(|a| a.port()).unwrap_or(0);
                                    let local_addrs = get_local_addrs(local_port);
                                    let query_msg = if local_addrs.is_empty() {
                                        format!("QUERY:{}", addr)
                                    } else {
                                        format!("QUERY:{}|{}", addr, local_addrs)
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
                            // Format: HOST_INFO:<public_addr>|<local1>;<local2>;...
                            // Eski format (backward compat): HOST_INFO:<public_addr>
                            signaling_deadline = None;
                            let info_str = msg_str.trim_start_matches("HOST_INFO:").trim();
                            let (public_str, local_str) = split_at_pipe(info_str);

                            if let Ok(pub_addr) = public_str.parse::<SocketAddr>() {
                                target_peer = Some(pub_addr);
                                peer_confirmed = false;
                                punch_targets.clear();
                                punch_targets.push(pub_addr);

                                // Tüm local adresleri punch hedeflerine ekle (IPv4 + IPv6)
                                for local_addr in parse_addr_list(local_str, pub_addr) {
                                    punch_targets.push(local_addr);
                                }

                                punch_remaining = HOLE_PUNCH_ATTEMPTS;
                                let target_count = punch_targets.len();
                                *public_ip_store.lock().unwrap() = if target_count > 1 {
                                    format!("🔗 Bağlantı kuruluyor ({} adres deneniyor)...", target_count)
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
                            // Format: CLIENT_INFO:<public_addr>|<local1>;<local2>;...
                            let info_str = msg_str.trim_start_matches("CLIENT_INFO:").trim();
                            let (public_str, local_str) = split_at_pipe(info_str);

                            if let Ok(pub_addr) = public_str.parse::<SocketAddr>() {
                                punch_targets.clear();
                                punch_targets.push(pub_addr);

                                for local_addr in parse_addr_list(local_str, pub_addr) {
                                    punch_targets.push(local_addr);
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
                    let local_port = s.local_addr().map(|a| a.port()).unwrap_or(0);
                    let local_addrs = get_local_addrs(local_port);
                    let reg_msg = if local_addrs.is_empty() {
                        format!("REGISTER:{}", room_id)
                    } else {
                        format!("REGISTER:{}|{}", room_id, local_addrs)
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

/// `"<public>|<local1>;<local2>"` → `("<public>", "<local1>;<local2>")`
/// Pipe yoksa sağ taraf boş string döner.
fn split_at_pipe(s: &str) -> (&str, &str) {
    if let Some(pos) = s.find('|') {
        (&s[..pos], &s[pos + 1..])
    } else {
        (s, "")
    }
}

/// IP adresinin yerel ağ adresi olup olmadığını kontrol eder.
/// IPv4: RFC1918 private + link-local + loopback
/// IPv6: loopback (::1) + link-local (fe80::/10) + ULA (fc00::/7)
fn is_local_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            v4.is_private() || v4.is_link_local() || v4.is_loopback()
        }
        std::net::IpAddr::V6(v6) => {
            if v6.is_loopback() { return true; }
            // fe80::/10 link-local
            if v6.is_unicast_link_local() { return true; }
            // fc00::/7 ULA (Unique Local Address)
            let first = v6.octets()[0];
            first == 0xfc || first == 0xfd
        }
    }
}

/// Host'tan gelen LIST mesajını parse eder ve shared_participants'ı günceller.
///
/// Format: `LIST:<host_muted>:<host_nick>|<nick>:<muted>,...`
/// (IPv6 uyumlu — addr bilgisi taşınmaz, sadece nick:muted)
fn parse_list_message(
    list_content: &str,
    shared: &Arc<Mutex<Vec<String>>>,
    local_nick: &str,
    local_muted: bool,
) {
    let mut parsed: Vec<String> = Vec::new();

    if let Some(pipe_pos) = list_content.find('|') {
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
            // Format: <nick>:<muted>  (IPv6-safe: addr içermez)
            if let Some(colon) = entry.rfind(':') {
                let nick = entry[..colon].trim();
                let is_muted: bool = entry[colon + 1..].trim().parse().unwrap_or(false);
                if nick == local_nick { continue; }
                parsed.push(if is_muted {
                    format!("{} — Mikrofon Kapalı", nick)
                } else {
                    nick.to_string()
                });
            }
        }
    } else {
        // Eski format fallback (sadece host muted bilgisi)
        let host_muted: bool = list_content.splitn(2, ':').next()
            .and_then(|s| s.parse().ok()).unwrap_or(false);
        parsed.push(if host_muted {
            "Oda Sahibi (Host) — Mikrofon Kapalı".to_string()
        } else {
            "Oda Sahibi (Host)".to_string()
        });
    }

    let self_entry = self_display(local_nick, local_muted);
    let mut final_list = vec![self_entry];
    final_list.extend(parsed);
    *shared.lock().unwrap() = final_list;
}

/// Tüm istemcilere güncel katılımcı listesini yayınlar.
///
/// Format: `LIST:<host_muted>:<host_nick>|<nick>:<muted>,...`
/// (IPv6-safe: addr bilgisi taşınmaz)
async fn broadcast_list(
    socket: &UdpSocket,
    clients: &HashMap<SocketAddr, ClientInfo>,
    shared: &Arc<Mutex<Vec<String>>>,
    host_muted: bool,
    host_nick: &str,
) {
    let mut display: Vec<String> = vec![self_display(host_nick, host_muted)];
    let mut entries: Vec<String> = Vec::new();

    for (_addr, info) in clients {
        display.push(if info.is_muted {
            format!("{} — Mikrofon Kapalı", info.nick)
        } else {
            info.nick.clone()
        });
        // Sadece nick:muted — IPv6 adreslerindeki ':' parse'ı bozmaz
        entries.push(format!("{}:{}", info.nick, info.is_muted));
    }

    *shared.lock().unwrap() = display;

    let msg = format!("LIST:{}:{}|{}", host_muted, host_nick, entries.join(","));
    for addr in clients.keys() {
        let _ = socket.send_to(msg.as_bytes(), addr).await;
    }
}