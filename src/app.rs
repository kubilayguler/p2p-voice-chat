use eframe::egui;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc as tokio_mpsc;
use std::sync::mpsc as std_mpsc;

use crate::network::AppCommand;
use crate::audio::start_audio_engine;

// ── Nick Kayıt/Okuma ───────────────────────────────────────────────────────────

/// Kaydedilmiş nick'i %APPDATA%\p2p_chat_nick.txt'den okur.
/// Dosya yoksa veya geçersizse None döner.
pub fn read_saved_nick() -> Option<String> {
    let appdata = std::env::var("APPDATA").unwrap_or_else(|_| ".".to_string());
    let path = std::path::PathBuf::from(appdata).join("p2p_chat_nick.txt");
    std::fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| is_valid_nick(s))
}

/// Nick'i %APPDATA%\p2p_chat_nick.txt dosyasına kaydeder.
pub fn save_nick(nick: &str) {
    let appdata = std::env::var("APPDATA").unwrap_or_else(|_| ".".to_string());
    let path = std::path::PathBuf::from(appdata).join("p2p_chat_nick.txt");
    let _ = std::fs::write(path, nick.trim());
}

/// Nick geçerlilik kontrolü: 2-20 karakter, protokol ayraçları içermemeli.
pub fn is_valid_nick(nick: &str) -> bool {
    let n = nick.trim();
    n.len() >= 2 && n.len() <= 20 && !n.contains(':') && !n.contains('|')
}

// ── Uygulama Durumu ────────────────────────────────────────────────────────────

#[derive(PartialEq)]
pub enum AppState {
    /// İlk açılışta nick girişi bekleniyor
    NickEntry,
    /// Ana menü (oda oluştur / katıl)
    Menu,
    /// Odada aktif bağlantı
    InRoom(String),
}

// ── Uygulama Yapısı ────────────────────────────────────────────────────────────

pub struct VoiceChatApp {
    pub state: AppState,
    /// Kullanıcının seçtiği/doğrulanmış nick
    pub nick: String,
    /// Nick giriş ekranındaki geçici değer
    pub nick_input: String,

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
    /// WinAPI show sonrası eframe state'ini senkronize etmek için
    pub show_request: Arc<AtomicBool>,
}

// ── egui Güncelleme Döngüsü ────────────────────────────────────────────────────

impl eframe::App for VoiceChatApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Pencere kapatma: X butonunda tepsi'ye gizle
        if ctx.input(|i| i.viewport().close_requested()) {
            if self.is_exiting {
                // Tamamen kapat
            } else {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                self.is_visible = false;
            }
        }

        // WinAPI ile gösterildiğinde eframe state'ini güncelle
        if self.show_request.swap(false, Ordering::SeqCst) {
            self.is_visible = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        }

        ctx.request_repaint_after(Duration::from_millis(200));

        egui::CentralPanel::default().show(ctx, |ui| {
            match &self.state {

                // ── Nick Giriş Ekranı ──────────────────────────────────────────
                AppState::NickEntry => {
                    ui.add_space(20.0);
                    ui.heading("👋 Hoş Geldiniz!");
                    ui.add_space(8.0);
                    ui.label("Devam etmek için bir kullanıcı adı girin.");
                    ui.label(
                        egui::RichText::new("(2-20 karakter, ':' ve '|' karakterleri kullanılamaz)")
                            .small()
                            .color(egui::Color32::GRAY),
                    );
                    ui.add_space(12.0);

                    // Nick giriş kutusu
                    let response = ui.add(
                        egui::TextEdit::singleline(&mut self.nick_input)
                            .hint_text("Kullanıcı adı...")
                            .desired_width(220.0),
                    );

                    // Enter tuşu veya buton ile devam
                    let nick_trimmed = self.nick_input.trim().to_string();
                    let valid = is_valid_nick(&nick_trimmed);

                    let enter_pressed =
                        response.lost_focus() && ctx.input(|i| i.key_pressed(egui::Key::Enter));

                    ui.add_space(8.0);
                    if ui
                        .add_enabled(valid, egui::Button::new("▶  Devam Et"))
                        .clicked()
                        || (enter_pressed && valid)
                    {
                        self.nick = nick_trimmed.clone();
                        save_nick(&nick_trimmed);
                        self.state = AppState::Menu;
                    }

                    if !self.nick_input.trim().is_empty() && !valid {
                        ui.add_space(6.0);
                        ui.colored_label(
                            egui::Color32::from_rgb(220, 80, 80),
                            "Kullanıcı adı 2-20 karakter olmalı ve ':' veya '|' içermemeli.",
                        );
                    }
                }

                // ── Ana Menü ───────────────────────────────────────────────────
                AppState::Menu => {
                    ui.heading("P2P Sesli Sohbet - Ayarlar");
                    ui.separator();

                    // Kullanıcı adı satırı
                    ui.horizontal(|ui| {
                        ui.label("👤 Kullanıcı Adı:");
                        ui.strong(&self.nick);
                        if ui.small_button("Değiştir").clicked() {
                            self.nick_input = self.nick.clone();
                            self.state = AppState::NickEntry;
                        }
                    });
                    ui.separator();

                    ui.label("Mikrofon:");
                    egui::ComboBox::from_id_source("mic_box")
                        .selected_text(&self.selected_input)
                        .show_ui(ui, |ui| {
                            for dev in &self.input_devices {
                                ui.selectable_value(&mut self.selected_input, dev.clone(), dev);
                            }
                        });

                    ui.label("Hoparlör:");
                    egui::ComboBox::from_id_source("spk_box")
                        .selected_text(&self.selected_output)
                        .show_ui(ui, |ui| {
                            for dev in &self.output_devices {
                                ui.selectable_value(&mut self.selected_output, dev.clone(), dev);
                            }
                        });

                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.label("Oda Adı (Host):");
                        ui.text_edit_singleline(&mut self.port);
                    });

                    if ui.button("Oda Oluştur (Host)").clicked() {
                        if !self.port.trim().is_empty() {
                            self.state = AppState::InRoom("Host olarak odadasın.".to_string());
                            self.start_room(true);
                        }
                    }

                    ui.add_space(20.0);
                    ui.horizontal(|ui| {
                        ui.label("Oda Adı (Katıl):");
                        ui.text_edit_singleline(&mut self.target_ip);
                    });

                    if ui.button("Odaya Katıl").clicked() {
                        if !self.target_ip.trim().is_empty() {
                            self.state = AppState::InRoom(
                                format!("{} odasına bağlanılıyor...", self.target_ip)
                            );
                            self.start_room(false);
                        }
                    }
                }

                // ── Aktif Oda ──────────────────────────────────────────────────
                AppState::InRoom(status_text) => {
                    ui.heading("🎙 Aktif Oda");
                    ui.label(status_text);
                    ui.separator();

                    // Bağlantı durumu
                    let ext_ip = self.public_ip.lock().unwrap().clone();
                    if !ext_ip.is_empty() {
                        ui.group(|ui| {
                            // Renk: başarı yeşil, hata kırmızı, uyarı sarı, nötr gri
                            let color = if ext_ip.starts_with('✅') {
                                egui::Color32::from_rgb(80, 200, 80)
                            } else if ext_ip.starts_with('❌') {
                                egui::Color32::from_rgb(220, 80, 80)
                            } else if ext_ip.starts_with('⚠') {
                                egui::Color32::from_rgb(230, 180, 50)
                            } else {
                                egui::Color32::from_rgb(160, 160, 160)
                            };
                            ui.label(
                                egui::RichText::new(&ext_ip).color(color).small(),
                            );
                        });
                        ui.separator();
                    }

                    // Mikrofon toggle
                    ui.horizontal(|ui| {
                        let mut muted = self.is_muted.load(Ordering::Relaxed);
                        let button_text =
                            if muted { "🔇 Mikrofon Kapalı" } else { "🎤 Mikrofon Açık" };
                        if ui.toggle_value(&mut muted, button_text).changed() {
                            self.is_muted.store(muted, Ordering::Relaxed);
                            let _ = self.tx_cmd.send(AppCommand::Mute(muted));
                        }
                    });

                    // Ses seviyesi kaydırıcısı
                    ui.horizontal(|ui| {
                        ui.label("🔊 Ses:");
                        let current_vol = *self.volume.lock().unwrap();
                        let mut vol_pct = (current_vol.sqrt() * 100.0).round() as i32;
                        if ui
                            .add(egui::Slider::new(&mut vol_pct, 0..=400).suffix("%"))
                            .changed()
                        {
                            let new_vol = (vol_pct as f32 / 100.0).powf(2.0);
                            *self.volume.lock().unwrap() = new_vol;
                        }
                    });

                    ui.separator();

                    // Katılımcı listesi
                    ui.label(egui::RichText::new("👥 Katılımcılar").strong());
                    let clients = self.participants.lock().unwrap().clone();
                    if clients.is_empty() {
                        ui.label(
                            egui::RichText::new("Odada henüz kimse yok...")
                                .italics()
                                .color(egui::Color32::GRAY),
                        );
                    } else {
                        for p in &clients {
                            ui.horizontal(|ui| {
                                if p.ends_with("— Mikrofon Kapalı") {
                                    let clean = p.trim_end_matches("— Mikrofon Kapalı").trim_end_matches(' ');
                                    ui.label(format!("👤 {}", clean));
                                    ui.label(
                                        egui::RichText::new("🔇")
                                            .color(egui::Color32::from_rgb(220, 80, 80)),
                                    );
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

// ── Oda Başlatma ───────────────────────────────────────────────────────────────

impl VoiceChatApp {
    fn start_room(&mut self, is_host: bool) {
        *self.public_ip.lock().unwrap() = String::new();

        let (tx_mic, rx_mic) = tokio_mpsc::unbounded_channel();
        let (tx_speaker, rx_speaker) = std_mpsc::channel();
        let running_flag = Arc::new(AtomicBool::new(true));
        self.audio_running = Some(running_flag.clone());

        start_audio_engine(
            self.selected_input.clone(),
            self.selected_output.clone(),
            tx_mic,
            rx_speaker,
            running_flag,
            self.is_muted.clone(),
            self.volume.clone(),
        );

        if is_host {
            let _ = self.tx_cmd.send(AppCommand::Host {
                port: self.port.clone(),
                nick: self.nick.clone(),
                rx_mic,
                tx_speaker,
            });
        } else {
            let _ = self.tx_cmd.send(AppCommand::Join {
                addr: self.target_ip.clone(),
                nick: self.nick.clone(),
                rx_mic,
                tx_speaker,
            });
        }

        // Başlangıç mikrofon durumunu bildir
        let muted = self.is_muted.load(Ordering::Relaxed);
        let _ = self.tx_cmd.send(AppCommand::Mute(muted));
    }
}