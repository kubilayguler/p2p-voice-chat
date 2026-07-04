use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::net::UdpSocket;
use tokio::sync::mpsc as tokio_mpsc;
use std::sync::mpsc as std_mpsc;

// AWS Sunucunun Sabit IP'si ve Portu (Buraya kendi EC2 Public IP'ni yazacaksın)
const AWS_SIGNALING_SERVER: &str = "52.59.232.233:5555"; 

pub enum AppCommand {
    Host { port: String, rx_mic: tokio_mpsc::UnboundedReceiver<Vec<u8>>, tx_speaker: std_mpsc::Sender<Vec<u8>> },
    Join { addr: String, rx_mic: tokio_mpsc::UnboundedReceiver<Vec<u8>>, tx_speaker: std_mpsc::Sender<Vec<u8>> },
    Mute(bool),
    Disconnect,
}

struct ClientInfo {
    last_seen: Instant,
    is_muted: bool,
}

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

    let mut rx_mic_opt: Option<tokio_mpsc::UnboundedReceiver<Vec<u8>>> = None;
    let mut tx_speaker_opt: Option<std_mpsc::Sender<Vec<u8>>> = None;

    let mut cleanup_interval = tokio::time::interval(Duration::from_secs(2));
    let mut heartbeat_interval = tokio::time::interval(Duration::from_secs(1));
    let mut signaling_register_interval = tokio::time::interval(Duration::from_secs(10));

    loop {
        tokio::select! {
            cmd_opt = rx_cmd.recv() => {
                if let Some(cmd) = cmd_opt {
                    match cmd {
                        AppCommand::Host { port, rx_mic, tx_speaker } => {
                            if let Ok(s) = UdpSocket::bind("0.0.0.0:0").await {
                                let reg_msg = format!("REGISTER:{}", port);
                                let _ = s.send_to(reg_msg.as_bytes(), AWS_SIGNALING_SERVER).await;

                                current_room_id = Some(port.clone());
                                socket = Some(s);
                                is_host = true;
                                clients.clear();
                                target_peer = None;
                                rx_mic_opt = Some(rx_mic);
                                tx_speaker_opt = Some(tx_speaker);
                                *shared_participants.lock().unwrap() = vec![if local_muted { "(Sen) Host (Mikrofon Kapalı)".to_string() } else { "(Sen) Host".to_string() }];
                                *public_ip_store.lock().unwrap() = format!("AWS Odası Açıldı: {}", port);
                            }
                        }
                        AppCommand::Join { addr, rx_mic, tx_speaker } => {
                            if let Ok(s) = UdpSocket::bind("0.0.0.0:0").await {
                                let query_msg = format!("QUERY:{}", addr);
                                let _ = s.send_to(query_msg.as_bytes(), AWS_SIGNALING_SERVER).await;

                                current_room_id = None;
                                socket = Some(s);
                                is_host = false;
                                target_peer = None;
                                rx_mic_opt = Some(rx_mic);
                                tx_speaker_opt = Some(tx_speaker);
                                *public_ip_store.lock().unwrap() = "Oda aranıyor...".to_string();
                            }
                        }
                        AppCommand::Mute(muted) => {
                            local_muted = muted;
                            if is_host {
                                if let Some(s) = socket.as_ref() {
                                    broadcast_list(s, &clients, &shared_participants, local_muted).await;
                                }
                            } else if let Some(peer) = target_peer {
                                if let Some(s) = socket.as_ref() {
                                    let msg = format!("MUTE:{}", local_muted);
                                    let _ = s.send_to(msg.as_bytes(), peer).await;
                                }
                            }
                        }
                        AppCommand::Disconnect => {
                            socket = None;
                            clients.clear();
                            is_host = false;
                            target_peer = None;
                            current_room_id = None;
                            rx_mic_opt = None;
                            tx_speaker_opt = None;
                            shared_participants.lock().unwrap().clear();
                            *public_ip_store.lock().unwrap() = String::new();
                        }
                    }
                } else { break; }
            }

            opus_opt = async {
                if let Some(rx) = rx_mic_opt.as_mut() { rx.recv().await } else { std::future::pending().await }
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

            result = async { socket.as_ref().unwrap().recv_from(&mut buf).await }, if socket.is_some() => {
                if let Ok((len, addr)) = result {
                    let msg = String::from_utf8_lossy(&buf[..len]);
                    
                    if addr.to_string() == AWS_SIGNALING_SERVER {
                        if msg.starts_with("HOST_INFO:") {
                            if let Ok(h_addr) = msg.trim_start_matches("HOST_INFO:").parse::<SocketAddr>() {
                                target_peer = Some(h_addr);
                                *public_ip_store.lock().unwrap() = format!("Bağlandı (P2P): {}", h_addr);
                                let _ = socket.as_ref().unwrap().send_to(b"HELLO", h_addr).await;
                                // Send current mute status
                                let mute_msg = format!("MUTE:{}", local_muted);
                                let _ = socket.as_ref().unwrap().send_to(mute_msg.as_bytes(), h_addr).await;
                            }
                        }
                        else if msg.starts_with("CLIENT_INFO:") {
                            if let Ok(c_addr) = msg.trim_start_matches("CLIENT_INFO:").parse::<SocketAddr>() {
                                clients.insert(c_addr, ClientInfo { last_seen: Instant::now(), is_muted: false });
                                broadcast_list(socket.as_ref().unwrap(), &clients, &shared_participants, local_muted).await;
                                let _ = socket.as_ref().unwrap().send_to(b"HELLO", c_addr).await;
                            }
                        }
                    } 
                    else {
                        let is_hello = len == 5 && &buf[..5] == b"HELLO";
                        let is_ping = len == 4 && &buf[..4] == b"PING";
                        let is_list = len >= 5 && &buf[..5] == b"LIST:";
                        let is_mute = len >= 5 && &buf[..5] == b"MUTE:";
                        
                        if is_host {
                            if is_hello {
                                clients.insert(addr, ClientInfo { last_seen: Instant::now(), is_muted: false });
                                broadcast_list(socket.as_ref().unwrap(), &clients, &shared_participants, local_muted).await;
                            } else if is_ping {
                                if let Some(info) = clients.get_mut(&addr) {
                                    info.last_seen = Instant::now();
                                } else {
                                    clients.insert(addr, ClientInfo { last_seen: Instant::now(), is_muted: false });
                                }
                            } else if is_mute {
                                let mute_val: bool = String::from_utf8_lossy(&buf[5..len]).parse().unwrap_or(false);
                                if let Some(info) = clients.get_mut(&addr) {
                                    info.is_muted = mute_val;
                                    info.last_seen = Instant::now();
                                } else {
                                    clients.insert(addr, ClientInfo { last_seen: Instant::now(), is_muted: mute_val });
                                }
                                broadcast_list(socket.as_ref().unwrap(), &clients, &shared_participants, local_muted).await;
                            } else if !is_list {
                                if let Some(info) = clients.get_mut(&addr) {
                                    info.last_seen = Instant::now();
                                } else {
                                    clients.insert(addr, ClientInfo { last_seen: Instant::now(), is_muted: false });
                                }
                                for (client_addr, _) in &clients {
                                    if *client_addr != addr { let _ = socket.as_ref().unwrap().send_to(&buf[..len], client_addr).await; }
                                }
                                if let Some(tx) = &tx_speaker_opt { let _ = tx.send(buf[..len].to_vec()); }
                            }
                        } else {
                            if is_list {
                                let list_str = String::from_utf8_lossy(&buf[5..len]);
                                let parts: Vec<&str> = list_str.splitn(2, ':').collect();
                                if parts.len() == 2 {
                                    let host_muted: bool = parts[0].parse().unwrap_or(false);
                                    let clients_str = parts[1];
                                    let mut new_list = Vec::new();
                                    let host_name = if host_muted {
                                        "Oda Sahibi (Host) (Mikrofon Kapalı)".to_string()
                                    } else {
                                        "Oda Sahibi (Host)".to_string()
                                    };
                                    new_list.push(host_name);
                                    for client_info_str in clients_str.split(',') {
                                        if client_info_str.is_empty() { continue; }
                                        let sub_parts: Vec<&str> = client_info_str.rsplitn(2, ':').collect();
                                        if sub_parts.len() == 2 {
                                            let is_muted: bool = sub_parts[0].parse().unwrap_or(false);
                                            let ip_port = sub_parts[1];
                                            if is_muted {
                                                new_list.push(format!("{} (Mikrofon Kapalı)", ip_port));
                                            } else {
                                                new_list.push(ip_port.to_string());
                                            }
                                        }
                                    }
                                    *shared_participants.lock().unwrap() = new_list;
                                }
                            } else if !is_hello && !is_ping && !is_mute {
                                if let Some(tx) = &tx_speaker_opt { let _ = tx.send(buf[..len].to_vec()); }
                            }
                        }
                    }
                }
            }

            _ = signaling_register_interval.tick(), if is_host && socket.is_some() => {
                if let Some(ref room_id) = current_room_id {
                    let reg_msg = format!("REGISTER:{}", room_id);
                    let _ = socket.as_ref().unwrap().send_to(reg_msg.as_bytes(), AWS_SIGNALING_SERVER).await;
                }
            }

            _ = cleanup_interval.tick(), if is_host => {
                let now = Instant::now();
                let before_count = clients.len();
                clients.retain(|_, info| now.duration_since(info.last_seen) < Duration::from_secs(15));
                if clients.len() != before_count {
                    broadcast_list(socket.as_ref().unwrap(), &clients, &shared_participants, local_muted).await;
                }
            }

            _ = heartbeat_interval.tick(), if socket.is_some() => {
                if is_host {
                    for (client_addr, _) in &clients {
                        let _ = socket.as_ref().unwrap().send_to(b"PING", client_addr).await;
                    }
                } else if let Some(peer) = target_peer {
                    let _ = socket.as_ref().unwrap().send_to(b"PING", peer).await;
                }
            }
        }
    }
}

async fn broadcast_list(socket: &UdpSocket, clients: &HashMap<SocketAddr, ClientInfo>, shared: &Arc<Mutex<Vec<String>>>, host_muted: bool) {
    let mut list_display = vec![if host_muted { "(Sen) Host (Mikrofon Kapalı)".to_string() } else { "(Sen) Host".to_string() }];
    let mut ip_list = Vec::new();
    for (addr, info) in clients {
        let display_name = if info.is_muted {
            format!("{} (Mikrofon Kapalı)", addr)
        } else {
            addr.to_string()
        };
        list_display.push(display_name);
        ip_list.push(format!("{}:{}", addr, info.is_muted));
    }
    *shared.lock().unwrap() = list_display;
    let msg = format!("LIST:{}:{}", host_muted, ip_list.join(","));
    for addr in clients.keys() { let _ = socket.send_to(msg.as_bytes(), addr).await; }
}