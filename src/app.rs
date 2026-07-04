use eframe::egui;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc as tokio_mpsc;
use std::sync::mpsc as std_mpsc;

use crate::network::AppCommand;
use crate::audio::start_audio_engine;

#[derive(PartialEq)]
pub enum AppState {
    Menu,
    InRoom(String),
}

pub struct VoiceChatApp {
    pub state: AppState,
    pub target_ip: String,
    pub port: String,
    pub tx_cmd: tokio_mpsc::UnboundedSender<AppCommand>,
    
    pub is_muted: Arc<AtomicBool>,
    pub volume: Arc<Mutex<f32>>,
    pub audio_running: Option<Arc<AtomicBool>>,
    
    pub input_devices: Vec<String>,
    pub output_devices: Vec<String>,
    pub selected_input: String,
    pub selected_output: String,

    pub participants: Arc<Mutex<Vec<String>>>,
    pub public_ip: Arc<Mutex<String>>,

    pub is_visible: bool,
    pub is_exiting: bool,
    #[allow(dead_code)]
    pub tray_icon: Option<tray_icon::TrayIcon>,
    pub update_status: Arc<Mutex<Option<String>>>,
}

impl eframe::App for VoiceChatApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if ctx.input(|i| i.viewport().close_requested()) {
            if self.is_exiting {
                // Let the app close
            } else {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                self.is_visible = false;
            }
        }

        while let Ok(event) = tray_icon::menu::MenuEvent::receiver().try_recv() {
            if event.id.as_ref() == "quit" {
                self.is_exiting = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            } else if event.id.as_ref() == "show_hide" {
                self.is_visible = !self.is_visible;
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(self.is_visible));
            }
        }

        while let Ok(event) = tray_icon::TrayIconEvent::receiver().try_recv() {
            match event {
                tray_icon::TrayIconEvent::Click { .. } | tray_icon::TrayIconEvent::DoubleClick { .. } => {
                    self.is_visible = !self.is_visible;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(self.is_visible));
                }
                _ => {}
            }
        }

        ctx.request_repaint_after(Duration::from_millis(200));

        egui::CentralPanel::default().show(ctx, |ui| {
            match &self.state {
                AppState::Menu => {
                    ui.heading("P2P Sesli Sohbet - Ayarlar");
                    ui.separator();

                    ui.label("Mikrofon:");
                    egui::ComboBox::from_id_source("mic_box").selected_text(&self.selected_input).show_ui(ui, |ui| {
                        for dev in &self.input_devices { ui.selectable_value(&mut self.selected_input, dev.clone(), dev); }
                    });

                    ui.label("Hoparlör:");
                    egui::ComboBox::from_id_source("spk_box").selected_text(&self.selected_output).show_ui(ui, |ui| {
                        for dev in &self.output_devices { ui.selectable_value(&mut self.selected_output, dev.clone(), dev); }
                    });

                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.label("Oda Adı (Host):");
                        ui.text_edit_singleline(&mut self.port);
                    });

                    if ui.button("Oda Oluştur (Host)").clicked() {
                        self.state = AppState::InRoom("Host olarak odadasın.".to_string());
                        self.start_room(true);
                    }

                    ui.add_space(20.0);
                    ui.horizontal(|ui| {
                        ui.label("Oda Adı (Katıl):");
                        ui.text_edit_singleline(&mut self.target_ip);
                    });

                    if ui.button("Odaya Katıl").clicked() {
                        self.state = AppState::InRoom(format!("{} odasına bağlanılıyor...", self.target_ip));
                        self.start_room(false);
                    }

                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.label(format!("Mevcut Sürüm: v{}", env!("CARGO_PKG_VERSION")));
                        if ui.button("Güncellemeleri Kontrol Et").clicked() {
                            let status_clone = self.update_status.clone();
                            let current_version = env!("CARGO_PKG_VERSION").to_string();
                            *status_clone.lock().unwrap() = Some("Kontrol ediliyor...".to_string());
                            
                            std::thread::spawn(move || {
                                let url = "https://api.github.com/repos/kubilayguler/p2p-voice-chat/releases/latest";
                                // GitHub requires a User-Agent header
                                match ureq::get(url).set("User-Agent", "p2p-voice-chat-updater").call() {
                                    Ok(response) => {
                                        if let Ok(json) = response.into_json::<serde_json::Value>() {
                                            if let Some(tag_name) = json.get("tag_name").and_then(|t| t.as_str()) {
                                                let latest_version = tag_name.trim_start_matches('v');
                                                if latest_version != current_version {
                                                    *status_clone.lock().unwrap() = Some(format!("Yeni sürüm mevcut: {}", tag_name));
                                                } else {
                                                    *status_clone.lock().unwrap() = Some("Sürümünüz güncel!".to_string());
                                                }
                                            } else {
                                                *status_clone.lock().unwrap() = Some("Sürüm bilgisi alınamadı.".to_string());
                                            }
                                        } else {
                                            *status_clone.lock().unwrap() = Some("Yanıt okunamadı.".to_string());
                                        }
                                    }
                                    Err(_) => {
                                        *status_clone.lock().unwrap() = Some("Bağlantı hatası.".to_string());
                                    }
                                }
                            });
                        }
                    });
                    
                    if let Some(status) = self.update_status.lock().unwrap().as_ref() {
                        ui.label(egui::RichText::new(status).color(egui::Color32::YELLOW));
                    }
                }
                
                AppState::InRoom(status_text) => {
                    ui.heading("🎙 Aktif Oda");
                    ui.label(status_text);
                    ui.separator();

                    let ext_ip = self.public_ip.lock().unwrap().clone();
                    if !ext_ip.is_empty() {
                        ui.group(|ui| {
                            ui.label(egui::RichText::new("🌐 Durum:").color(egui::Color32::GREEN));
                            let mut ip_str = ext_ip;
                            ui.text_edit_singleline(&mut ip_str);
                        });
                        ui.separator();
                    }

                    ui.horizontal(|ui| {
                        let mut muted = self.is_muted.load(Ordering::Relaxed);
                        let button_text = if muted { "🔇 Mikrofon Kapalı" } else { "🎤 Mikrofon Açık" };
                        
                        if ui.toggle_value(&mut muted, button_text).changed() {
                            self.is_muted.store(muted, Ordering::Relaxed);
                            let _ = self.tx_cmd.send(AppCommand::Mute(muted));
                        }
                    });

                    ui.horizontal(|ui| {
                        ui.label("🔊 Ses:");
                        let current_vol = *self.volume.lock().unwrap();
                        let mut vol_pct = (current_vol.sqrt() * 100.0).round() as i32;
                        if ui.add(egui::Slider::new(&mut vol_pct, 0..=400).suffix("%")).changed() {
                            let new_vol = (vol_pct as f32 / 100.0).powf(2.0);
                            *self.volume.lock().unwrap() = new_vol;
                        }
                    });

                    ui.separator();
                    
                    ui.label(egui::RichText::new("👥 Katılımcılar").strong());
                    let clients = self.participants.lock().unwrap().clone();
                    if clients.is_empty() {
                        ui.label(egui::RichText::new("Odada henüz kimse yok...").italics());
                    } else {
                        for p in clients {
                            ui.horizontal(|ui| {
                                if p.ends_with(" (Mikrofon Kapalı)") {
                                    let clean_name = p.trim_end_matches(" (Mikrofon Kapalı)");
                                    ui.label(format!("👤 {}", clean_name));
                                    ui.label(egui::RichText::new("🔇 Mikrofon Kapalı").color(egui::Color32::from_rgb(255, 80, 80)));
                                } else {
                                    ui.label(format!("👤 {}", p));
                                }
                            });
                        }
                    }

                    ui.add_space(20.0);
                    if ui.button("❌ Odadan Çık").clicked() {
                        self.state = AppState::Menu;
                        let _ = self.tx_cmd.send(AppCommand::Disconnect);
                        if let Some(flag) = &self.audio_running {
                            flag.store(false, Ordering::Relaxed);
                        }
                    }
                }
            }
        });
    }
}

impl VoiceChatApp {
    fn start_room(&mut self, is_host: bool) {
        *self.public_ip.lock().unwrap() = String::new();

        let (tx_mic, rx_mic) = tokio_mpsc::unbounded_channel();
        let (tx_speaker, rx_speaker) = std_mpsc::channel();
        let running_flag = Arc::new(AtomicBool::new(true));
        self.audio_running = Some(running_flag.clone());

        start_audio_engine(
            self.selected_input.clone(), self.selected_output.clone(),
            tx_mic, rx_speaker, running_flag,
            self.is_muted.clone(), self.volume.clone(),
        );

        if is_host {
            let _ = self.tx_cmd.send(AppCommand::Host { port: self.port.clone(), rx_mic, tx_speaker });
        } else {
            let _ = self.tx_cmd.send(AppCommand::Join { addr: self.target_ip.clone(), rx_mic, tx_speaker });
        }

        let muted = self.is_muted.load(Ordering::Relaxed);
        let _ = self.tx_cmd.send(AppCommand::Mute(muted));
    }
}