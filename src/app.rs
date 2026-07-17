// ═══════════════════════════════════════════════════════════════════════════
//  src/app.rs  —  Gubilik  |  Diamond / Teal Karanlık Tema
// ═══════════════════════════════════════════════════════════════════════════

use eframe::egui;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc as tokio_mpsc;
use std::sync::mpsc as std_mpsc;

use crate::network::AppCommand;
use crate::audio::start_audio_engine;

// ── Nick kayıt / okuma ────────────────────────────────────────────────────────

pub fn read_saved_nick() -> Option<String> {
    let appdata = std::env::var("APPDATA").unwrap_or_else(|_| ".".to_string());
    let path = std::path::PathBuf::from(appdata).join("p2p_chat_nick.txt");
    std::fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| is_valid_nick(s))
}

pub fn save_nick(nick: &str) {
    let appdata = std::env::var("APPDATA").unwrap_or_else(|_| ".".to_string());
    let path = std::path::PathBuf::from(appdata).join("p2p_chat_nick.txt");
    let _ = std::fs::write(path, nick.trim());
}

pub fn is_valid_nick(nick: &str) -> bool {
    let n = nick.trim();
    n.len() >= 2 && n.len() <= 20 && !n.contains(':') && !n.contains('|')
}

// ── Uygulama durumu ───────────────────────────────────────────────────────────

#[derive(PartialEq)]
pub enum AppState {
    Updating,
    NickEntry,
    Menu,
    InRoom(String),
}

#[derive(Clone)]
pub struct DiscoveredRoom {
    pub name: String,
    pub participant_count: usize,
}

pub struct VoiceChatApp {
    pub state: AppState,
    pub nick: String,
    pub nick_input: String,

    pub show_create_modal: bool,
    pub create_focus_given: bool,
    pub room_name_input: String,

    pub show_join_modal: bool,
    pub join_focus_given: bool,
    pub join_room_input: String,

    pub discovered_rooms: Vec<DiscoveredRoom>,
    pub selected_discovered_room: Option<String>,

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
    pub show_request: Arc<AtomicBool>,
    
    pub update_status_text: Arc<Mutex<String>>,
    pub update_progress: Arc<Mutex<Option<f32>>>,
    pub rx_update: Option<std_mpsc::Receiver<bool>>,
}

// ── Renk paleti ───────────────────────────────────────────────────────────────

fn c_bg()       -> egui::Color32 { egui::Color32::from_rgb(0x0a, 0x0e, 0x14) }
fn c_panel()    -> egui::Color32 { egui::Color32::from_rgb(0x0f, 0x15, 0x20) }
fn c_card()     -> egui::Color32 { egui::Color32::from_rgb(0x12, 0x1c, 0x2c) }
fn c_teal()     -> egui::Color32 { egui::Color32::from_rgb(0x00, 0xc8, 0xc8) }
fn c_teal_dim() -> egui::Color32 { egui::Color32::from_rgb(0x00, 0x50, 0x58) }
fn c_purple()   -> egui::Color32 { egui::Color32::from_rgb(0x7b, 0x4f, 0xcf) }
fn c_white()    -> egui::Color32 { egui::Color32::from_rgb(0xe8, 0xea, 0xf0) }
fn c_gray()     -> egui::Color32 { egui::Color32::from_rgb(0x60, 0x75, 0x90) }
fn c_red()      -> egui::Color32 { egui::Color32::from_rgb(0xe5, 0x39, 0x35) }
fn c_green()    -> egui::Color32 { egui::Color32::from_rgb(0x00, 0xcc, 0x55) }
fn c_dark()     -> egui::Color32 { egui::Color32::from_rgb(0x06, 0x0b, 0x12) }
fn c_border()   -> egui::Color32 { egui::Color32::from_rgb(0x18, 0x28, 0x3c) }

fn trunc(s: &str, max: usize) -> String {
    if s.chars().count() > max {
        format!("{}…", s.chars().take(max).collect::<String>())
    } else {
        s.to_string()
    }
}

// ── eframe::App ───────────────────────────────────────────────────────────────

impl eframe::App for VoiceChatApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if ctx.input(|i| i.viewport().close_requested()) {
            if !self.is_exiting {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                self.is_visible = false;
            }
        }

        if self.show_request.swap(false, Ordering::SeqCst) {
            self.is_visible = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        }

        ctx.request_repaint_after(Duration::from_millis(200));

        let state_kind: u8 = match &self.state {
            AppState::Updating  => {
                if let Some(rx) = &self.rx_update {
                    if let Ok(has_update) = rx.try_recv() {
                        if !has_update {
                            let saved_nick = crate::app::read_saved_nick();
                            if let Some(n) = saved_nick {
                                self.nick = n;
                                self.state = AppState::Menu;
                            } else {
                                self.state = AppState::NickEntry;
                            }
                        }
                    }
                }
                0
            },
            AppState::NickEntry => 1,
            AppState::Menu      => 2,
            AppState::InRoom(_) => 3,
        };

        if state_kind == 3 {
            egui::TopBottomPanel::bottom("room_toolbar")
                .exact_height(82.0)
                .frame(
                    egui::Frame::none()
                        .fill(egui::Color32::from_rgb(0x07, 0x0d, 0x16))
                        .stroke(egui::Stroke::new(1.0, c_teal_dim())),
                )
                .show(ctx, |ui| self.draw_toolbar(ui));

            egui::CentralPanel::default()
                .frame(egui::Frame::none().fill(c_bg()))
                .show(ctx, |ui| self.draw_room(ui));
        } else {
            egui::CentralPanel::default()
                .frame(egui::Frame::none().fill(c_bg()))
                .show(ctx, |ui| match state_kind {
                    0 => self.draw_updating(ui, ctx),
                    1 => self.draw_nick_entry(ui, ctx),
                    2 => self.draw_menu(ui, ctx),
                    _ => {}
                });

            if self.show_create_modal { self.draw_create_modal(ctx); }
            if self.show_join_modal   { self.draw_join_modal(ctx);   }
        }
    }
}

// ═══════════════════════════════════════════════════════════════════════════════
//  Ekran çizim metodları
// ═══════════════════════════════════════════════════════════════════════════════

impl VoiceChatApp {

    // ── 0. Güncelleme ekranı ─────────────────────────────────────────────────

    fn draw_updating(&mut self, ui: &mut egui::Ui, _ctx: &egui::Context) {
        let h = ui.available_height();
        ui.add_space(h * 0.35);

        ui.vertical_centered(|ui| {
            ui.label(
                egui::RichText::new("Gubilik")
                    .size(44.0)
                    .color(c_teal())
                    .strong(),
            );
            ui.add_space(8.0);
            
            let status = self.update_status_text.lock().unwrap().clone();
            ui.label(
                egui::RichText::new(status)
                    .size(16.0)
                    .color(c_white()),
            );

            ui.add_space(24.0);

            let progress = *self.update_progress.lock().unwrap();
            if let Some(p) = progress {
                let w = 300.0;
                let (rect, _) = ui.allocate_exact_size(egui::vec2(w, 8.0), egui::Sense::hover());
                ui.painter().rect_filled(rect, 4.0, c_panel());
                
                let fill_w = w * p.clamp(0.0, 1.0);
                if fill_w > 0.0 {
                    let fill_rect = egui::Rect::from_min_size(rect.min, egui::vec2(fill_w, 8.0));
                    ui.painter().rect_filled(fill_rect, 4.0, c_teal());
                }
            } else {
                ui.add(egui::Spinner::new().size(24.0).color(c_teal()));
            }
        });
    }

    // ── 1. Nick giriş ekranı ─────────────────────────────────────────────────

    fn draw_nick_entry(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let h = ui.available_height();
        ui.add_space(h * 0.14);

        ui.vertical_centered(|ui| {
            ui.add_space(20.0);
            ui.label(
                egui::RichText::new("Gubilik")
                    .size(44.0)
                    .color(c_teal())
                    .strong(),
            );
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new("P2P Sesli Sohbet")
                    .size(14.0)
                    .color(c_gray()),
            );

            ui.add_space(40.0);

            egui::Frame::none()
                .fill(c_panel())
                .stroke(egui::Stroke::new(1.5, c_teal_dim()))
                .rounding(egui::Rounding::same(16.0))
                .inner_margin(egui::Margin::same(32.0))
                .show(ui, |ui| {
                    ui.set_width(300.0);

                    ui.label(
                        egui::RichText::new("Kullanıcı Adı")
                            .size(14.0)
                            .color(c_gray()),
                    );
                    ui.add_space(8.0);

                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.nick_input)
                            .hint_text("Adınızı girin...")
                            .font(egui::FontId::proportional(20.0))
                            .desired_width(ui.available_width())
                            .margin(egui::vec2(10.0, 8.0)),
                    );

                    if !resp.has_focus() {
                        resp.request_focus();
                    }

                    let trimmed = self.nick_input.trim().to_string();
                    let valid   = is_valid_nick(&trimmed);
                    let enter   = resp.lost_focus()
                        && ctx.input(|i| i.key_pressed(egui::Key::Enter));

                    ui.add_space(16.0);

                    let clicked = ui
                        .add_enabled(
                            valid,
                            egui::Button::new(
                                egui::RichText::new("Devam Et")
                                    .size(16.0)
                                    .color(if valid { c_dark() } else { c_gray() }),
                            )
                            .fill(if valid { c_teal() } else { egui::Color32::from_rgb(0x1a, 0x28, 0x38) })
                            .min_size(egui::vec2(ui.available_width(), 44.0))
                            .rounding(egui::Rounding::same(8.0)),
                        )
                        .clicked();

                    if (clicked || (enter && valid)) && valid {
                        self.nick = trimmed.clone();
                        save_nick(&trimmed);
                        self.state = AppState::Menu;
                    }

                    if !self.nick_input.trim().is_empty() && !valid {
                        ui.add_space(8.0);
                        ui.label(
                            egui::RichText::new("2-20 karakter, ':' ve '|' içermemeli")
                                .size(12.0)
                                .color(c_red()),
                        );
                    }
                });
        });
    }

    // ── 2. Ana menü ──────────────────────────────────────────────────────────

    fn draw_menu(&mut self, ui: &mut egui::Ui, _ctx: &egui::Context) {

        // 1. Top row: Avatar / Nick Bar (küçük ve sağa dayalı)
        egui::Frame::none()
            .fill(egui::Color32::from_rgb(0x08, 0x10, 0x18)) // Koyu arkaplan
            .inner_margin(egui::Margin::symmetric(16.0, 12.0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.set_min_height(24.0); // Avatar yüksekliği kadar zorla ki hepsi aynı hizada ortalansın
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        // Sol taraf: Statik versiyon yazısı
                        ui.label(egui::RichText::new("v0.1.0").size(14.0).color(c_white()).strong());
                        ui.add_space(4.0);
                        ui.label(egui::RichText::new("(Güncel)").size(12.0).color(egui::Color32::from_rgb(0, 220, 120)));

                        // Sağ taraf: Avatar ve Nick
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.add(
                                egui::Button::new(egui::RichText::new("Değiştir").size(11.0).color(c_gray()))
                                    .fill(egui::Color32::from_rgb(0x12, 0x1e, 0x2b)) // Koyu buton
                                    .rounding(egui::Rounding::same(6.0))
                            ).clicked() {
                                self.nick_input = self.nick.clone();
                                self.state = AppState::NickEntry;
                            }
                            
                            ui.add_space(12.0);
                            
                            ui.label(
                                egui::RichText::new(&self.nick)
                                    .size(14.0)
                                    .color(c_white()),
                            );

                            ui.add_space(8.0);

                            let initial = self.nick.chars().next().unwrap_or('?').to_uppercase().next().unwrap_or('?').to_string();
                            let (rect, _) = ui.allocate_exact_size(egui::vec2(24.0, 24.0), egui::Sense::hover());
                            ui.painter().circle_filled(rect.center(), 12.0, c_teal());
                            ui.painter().text(
                                rect.center(),
                                egui::Align2::CENTER_CENTER,
                                initial,
                                egui::FontId::proportional(12.0),
                                c_dark(),
                            );
                        });
                    });
                });
            });

        // 2. Ana Gövde (Sol 16px, Sağ 48px, Alttan 32px boşluk)
        let body_w = ui.available_width() - 64.0; // 16 left + 48 right
        let body_h = ui.available_height() - 32.0;

        ui.add_space(24.0);

        ui.horizontal(|ui| {
            ui.add_space(16.0); // Sol Margin

            // Gövdeyi tam olarak ekran_genişliği - 32 olacak şekilde sınırlıyoruz.
            ui.vertical(|ui| {
                ui.set_min_width(body_w);
                ui.set_max_width(body_w);
                ui.set_max_height(body_h);

                // Aktif Odalar Başlığı ve Sağda Butonlar (aynı hizada)
                ui.horizontal(|ui| {
                    ui.set_min_height(32.0); // Katıl/Kur butonlarının yüksekliği kadar zorla
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.label(
                            egui::RichText::new("Aktif Odalar")
                                .size(18.0)
                                .color(c_teal())
                                .strong(),
                        );
                        ui.add_space(8.0);
                        if ui
                            .add(
                                egui::Button::new(egui::RichText::new("🔄 Yenile").size(12.0).color(c_gray()))
                                    .fill(egui::Color32::from_rgb(0x12, 0x1e, 0x2b))
                                    .stroke(egui::Stroke::new(1.0, c_border()))
                                    .rounding(egui::Rounding::same(6.0)),
                            )
                            .clicked()
                        {
                            // TODO: signaling LIST
                        }

                        // Sağ Taraf: Kur ve Katıl butonları
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        egui::RichText::new("Katıl")
                                            .size(14.0)
                                            .color(c_white())
                                            .strong(),
                                    )
                                    .fill(c_purple())
                                    .min_size(egui::vec2(100.0, 32.0))
                                    .rounding(egui::Rounding::same(8.0)),
                                )
                                .clicked()
                            {
                                self.show_join_modal = true;
                                self.join_focus_given = false;
                                self.join_room_input.clear();
                            }

                            ui.add_space(12.0);

                            if ui
                                .add(
                                    egui::Button::new(
                                        egui::RichText::new("Kur")
                                            .size(14.0)
                                            .color(c_dark())
                                            .strong(),
                                    )
                                    .fill(c_teal())
                                    .min_size(egui::vec2(100.0, 32.0))
                                    .rounding(egui::Rounding::same(8.0)),
                                )
                                .clicked()
                            {
                                self.show_create_modal = true;
                                self.create_focus_given = false;
                                self.room_name_input.clear();
                            }
                        });
                    });
                });

                ui.add_space(12.0);

                // 3. Tablo (Ekranı kaplayan container)
                let table_w = ui.available_width(); 
                let table_h = ui.available_height(); 

                egui::Frame::none()
                    .fill(c_panel())
                    .stroke(egui::Stroke::new(1.0, c_border()))
                    .rounding(egui::Rounding::same(12.0))
                    .show(ui, |ui| {
                        ui.set_min_width(table_w);
                        ui.set_max_width(table_w); // SAĞ MARGIN'in taşmasını engeller!
                        ui.set_min_height(table_h);
                        ui.set_max_height(table_h);

                        ui.vertical(|ui| {
                            // Başlık satırı
                            egui::Frame::none()
                                .fill(egui::Color32::from_rgb(0x0c, 0x18, 0x28))
                                .rounding(egui::Rounding::same(10.0))
                                .inner_margin(egui::Margin::symmetric(16.0, 8.0))
                                .show(ui, |ui| {
                                    ui.set_width(table_w - 2.0);
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            egui::RichText::new("ODA ADI")
                                                .size(11.0)
                                                .color(c_gray()),
                                        );
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                ui.label(
                                                    egui::RichText::new("KATILIMCILAR")
                                                        .size(11.0)
                                                        .color(c_gray()),
                                                );
                                            },
                                        );
                                    });
                                });

                        ui.separator();

                        let rooms = self.discovered_rooms.clone();

                        if rooms.is_empty() {
                            // Hiç oda yoksa ortala
                            ui.centered_and_justified(|ui| {
                                ui.label(
                                    egui::RichText::new("Hiç oda yok.")
                                        .size(14.0)
                                        .color(c_gray())
                                        .italics(),
                                );
                            });
                        } else {
                            egui::ScrollArea::vertical()
                                .auto_shrink([false; 2]) // Kalan tüm alanı kapla
                                .show(ui, |ui| {
                                    ui.set_width(table_w - 2.0);
                                    for room in &rooms {
                                        let is_sel = self.selected_discovered_room.as_deref() == Some(room.name.as_str());
                                        let row = egui::Frame::none()
                                            .fill(if is_sel { egui::Color32::from_rgb(0x00, 0x30, 0x35) } else { egui::Color32::TRANSPARENT })
                                            .inner_margin(egui::Margin::symmetric(16.0, 10.0))
                                            .show(ui, |ui| {
                                                ui.set_width(table_w - 2.0);
                                                ui.horizontal(|ui| {
                                                    ui.label(
                                                        egui::RichText::new(&room.name)
                                                        .size(14.0)
                                                        .color(if is_sel { c_teal() } else { c_white() }),
                                                    );
                                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                        ui.label(egui::RichText::new(format!("{} Kişi", room.participant_count)).size(13.0).color(c_gray()));
                                                    });
                                                });
                                            }).response;

                                        if row.interact(egui::Sense::click()).clicked() {
                                            self.selected_discovered_room = Some(room.name.clone());
                                            self.join_room_input = room.name.clone();
                                        }
                                        ui.separator();
                                    }
                                    
                                    if self.selected_discovered_room.is_some() {
                                        ui.add_space(16.0);
                                        egui::Frame::none()
                                            .inner_margin(egui::Margin::same(12.0))
                                            .show(ui, |ui| {
                                                ui.set_width(table_w - 2.0);
                                                if ui.add(
                                                    egui::Button::new(egui::RichText::new("Seçili Odaya Katıl").size(14.0).color(c_dark()))
                                                    .fill(c_teal())
                                                    .min_size(egui::vec2(ui.available_width(), 36.0))
                                                    .rounding(egui::Rounding::same(8.0))
                                                ).clicked() {
                                                    if let Some(room) = self.selected_discovered_room.clone() {
                                                        self.target_ip = room.clone();
                                                        self.state = AppState::InRoom(format!("{} odasına bağlanılıyor...", room));
                                                        self.start_room(false);
                                                    }
                                                }
                                            });
                                    }
                                });
                        }
                    });
                });
            });
        });
    }

    // ── 3a. "Oda Kur" modal overlay ──────────────────────────────────────────

    fn draw_create_modal(&mut self, ctx: &egui::Context) {
        let screen = ctx.screen_rect();
        let just_opened = !self.create_focus_given;

        ctx.layer_painter(egui::LayerId::new(
            egui::Order::Middle,
            egui::Id::new("create_dim"),
        ))
        .rect_filled(screen, 0.0, egui::Color32::from_black_alpha(165));

        let mw = 400.0_f32;
        let mh = 200.0_f32;
        let mpos = egui::pos2(screen.center().x - mw / 2.0, screen.center().y - mh / 2.0);
        let _modal_rect = egui::Rect::from_min_size(mpos, egui::vec2(mw, mh));

        let mut close = false;
        let mut do_create = false;

        egui::Area::new(egui::Id::new("create_modal_area"))
            .order(egui::Order::Foreground)
            .fixed_pos(mpos)
            .show(ctx, |ui| {
                egui::Frame::none()
                    .fill(c_panel())
                    .stroke(egui::Stroke::new(2.0, c_teal()))
                    .rounding(egui::Rounding::same(16.0))
                    .inner_margin(egui::Margin::same(28.0))
                    .show(ui, |ui| {
                        ui.set_width(mw - 56.0);

                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new("Oda Oluştur").size(18.0).color(c_teal()).strong());
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.add(egui::Button::new(egui::RichText::new("X").size(16.0).color(c_gray())).fill(egui::Color32::TRANSPARENT)).clicked() {
                                    close = true;
                                }
                            });
                        });

                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut self.room_name_input)
                                .hint_text("Oda adını girin...")
                                .font(egui::FontId::proportional(16.0))
                                .desired_width(ui.available_width())
                                .margin(egui::vec2(10.0, 8.0)),
                        );

                        if just_opened {
                            resp.request_focus();
                            self.create_focus_given = true;
                        }

                        let valid = !self.room_name_input.trim().is_empty();
                        let enter = resp.lost_focus() && ctx.input(|i| i.key_pressed(egui::Key::Enter));

                        ui.add_space(20.0);

                        ui.horizontal(|ui| {
                            if ui.add(egui::Button::new(egui::RichText::new("İptal").size(14.0).color(c_gray())).fill(egui::Color32::from_rgb(0x18, 0x25, 0x35)).min_size(egui::vec2(90.0, 36.0)).rounding(egui::Rounding::same(8.0))).clicked() {
                                close = true;
                            }
                            ui.add_space(8.0);
                            if ui.add_enabled(valid, egui::Button::new(egui::RichText::new("Oluştur").size(14.0).color(if valid { c_dark() } else { c_gray() })).fill(if valid { c_teal() } else { egui::Color32::from_rgb(0x18, 0x28, 0x38) }).min_size(egui::vec2(130.0, 36.0)).rounding(egui::Rounding::same(8.0))).clicked() || (enter && valid) {
                                do_create = true;
                            }
                        });
                    });
            });

        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            close = true;
        }

        if close { self.show_create_modal = false; }

        if do_create && !self.room_name_input.trim().is_empty() {
            let room = self.room_name_input.trim().to_string();
            self.port = room.clone();
            self.show_create_modal = false;
            self.state = AppState::InRoom(format!("\"{}\" odası — Host", room));
            self.start_room(true);
        }
    }

    // ── 3b. "Odaya Katıl" modal overlay ─────────────────────────────────────

    fn draw_join_modal(&mut self, ctx: &egui::Context) {
        let screen = ctx.screen_rect();
        let just_opened = !self.join_focus_given;

        ctx.layer_painter(egui::LayerId::new(
            egui::Order::Middle,
            egui::Id::new("join_dim"),
        ))
        .rect_filled(screen, 0.0, egui::Color32::from_black_alpha(165));

        let mw = 400.0_f32;
        let mh = 200.0_f32;
        let mpos = egui::pos2(screen.center().x - mw / 2.0, screen.center().y - mh / 2.0);
        let _modal_rect = egui::Rect::from_min_size(mpos, egui::vec2(mw, mh));

        let mut close = false;
        let mut do_join = false;

        egui::Area::new(egui::Id::new("join_modal_area"))
            .order(egui::Order::Foreground)
            .fixed_pos(mpos)
            .show(ctx, |ui| {
                egui::Frame::none()
                    .fill(c_panel())
                    .stroke(egui::Stroke::new(2.0, c_purple()))
                    .rounding(egui::Rounding::same(16.0))
                    .inner_margin(egui::Margin::same(28.0))
                    .show(ui, |ui| {
                        ui.set_width(mw - 56.0);

                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new("Odaya Katıl").size(18.0).color(c_purple()).strong());
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.add(egui::Button::new(egui::RichText::new("X").size(16.0).color(c_gray())).fill(egui::Color32::TRANSPARENT)).clicked() {
                                    close = true;
                                }
                            });
                        });

                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut self.join_room_input)
                                .hint_text("Oda adını girin...")
                                .font(egui::FontId::proportional(16.0))
                                .desired_width(ui.available_width())
                                .margin(egui::vec2(10.0, 8.0)),
                        );

                        if just_opened {
                            resp.request_focus();
                            self.join_focus_given = true;
                        }

                        let valid = !self.join_room_input.trim().is_empty();
                        let enter = resp.lost_focus() && ctx.input(|i| i.key_pressed(egui::Key::Enter));

                        ui.add_space(20.0);

                        ui.horizontal(|ui| {
                            if ui.add(egui::Button::new(egui::RichText::new("İptal").size(14.0).color(c_gray())).fill(egui::Color32::from_rgb(0x18, 0x25, 0x35)).min_size(egui::vec2(90.0, 36.0)).rounding(egui::Rounding::same(8.0))).clicked() {
                                close = true;
                            }
                            ui.add_space(8.0);
                            if ui.add_enabled(valid, egui::Button::new(egui::RichText::new("Katıl").size(14.0).color(if valid { c_white() } else { c_gray() })).fill(if valid { c_purple() } else { egui::Color32::from_rgb(0x18, 0x28, 0x38) }).min_size(egui::vec2(130.0, 36.0)).rounding(egui::Rounding::same(8.0))).clicked() || (enter && valid) {
                                do_join = true;
                            }
                        });
                    });
            });

        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            close = true;
        }

        if close { self.show_join_modal = false; }

        if do_join && !self.join_room_input.trim().is_empty() {
            let room = self.join_room_input.trim().to_string();
            self.target_ip = room.clone();
            self.show_join_modal = false;
            self.state = AppState::InRoom(format!("{} odasına bağlanılıyor...", room));
            self.start_room(false);
        }
    }

    // ── 4. Oda ekranı — dinamik katılımcı ızgarası ───────────────────────────

    fn draw_room(&mut self, ui: &mut egui::Ui) {
        let nick         = self.nick.clone();
        let my_muted     = self.is_muted.load(Ordering::Relaxed);
        let participants = self.participants.lock().unwrap().clone();
        let ext_ip       = self.public_ip.lock().unwrap().clone();
        let status_txt   = match &self.state {
            AppState::InRoom(s) => s.clone(),
            _                   => String::new(),
        };

        // ── Oda başlık çubuğu ─────────────────────────────────────────────
        let bar_w = ui.available_width();
        let (bar_rect, _) = ui.allocate_exact_size(egui::vec2(bar_w, 46.0), egui::Sense::hover());

        ui.painter().rect_filled(bar_rect, 0.0, c_panel());
        ui.painter().line_segment(
            [egui::pos2(bar_rect.min.x, bar_rect.max.y), egui::pos2(bar_rect.max.x, bar_rect.max.y)],
            egui::Stroke::new(1.0, c_border()),
        );

        let dot_c = egui::pos2(bar_rect.min.x + 16.0, bar_rect.center().y);
        ui.painter().circle_filled(dot_c, 5.0, c_green());

        ui.painter().text(
            egui::pos2(bar_rect.min.x + 28.0, bar_rect.center().y),
            egui::Align2::LEFT_CENTER,
            trunc(&status_txt, 50),
            egui::FontId::proportional(14.0),
            c_white(),
        );

        if !ext_ip.is_empty() {
            let ip_color = if ext_ip.contains("✅") { c_green() }
                else if ext_ip.contains("❌") { c_red() }
                else if ext_ip.contains("⚠") { egui::Color32::from_rgb(0xe0, 0xb0, 0x30) }
                else { c_gray() };
            ui.painter().text(
                egui::pos2(bar_rect.min.x + 28.0, bar_rect.center().y + 14.0),
                egui::Align2::LEFT_CENTER,
                trunc(&ext_ip.replace("✅", "").replace("❌", "").replace("⚠", "").trim(), 70),
                egui::FontId::proportional(10.5),
                ip_color,
            );
        }

        // Katılımcı listesi (Self dahil, ancak kopya olan (Sen)'leri temizle)
        let mut all_people = vec![];
        all_people.push((nick.clone(), my_muted, true));

        for p in &participants {
            if p.contains("(Sen)") { continue; }
            let muted = p.ends_with("— Mikrofon Kapalı");
            let name = if muted {
                p.trim_end_matches("— Mikrofon Kapalı").trim_end_matches(' ').to_string()
            } else {
                p.clone()
            };
            all_people.push((name, muted, false));
        }

        let count = all_people.len();

        ui.painter().text(
            egui::pos2(bar_rect.max.x - 16.0, bar_rect.center().y),
            egui::Align2::RIGHT_CENTER,
            format!("{} Kişi", count),
            egui::FontId::proportional(13.0),
            c_gray(),
        );

        // ── Dinamik Grid Hesaplaması ──────────────────────────────────────────
        let avail_w = ui.available_width() - 32.0;
        let avail_h = ui.available_height() - 32.0;
        
        let mut best_cols = 1;
        let mut best_card_w = avail_w;
        let mut best_card_h = avail_h;

        for cols in 1..=count {
            let rows = (count + cols - 1) / cols;
            let spacing = 16.0;
            
            let card_w = (avail_w - (cols - 1) as f32 * spacing) / cols as f32;
            let card_h = (avail_h - (rows - 1) as f32 * spacing) / rows as f32;

            let effective_size = card_w.min(card_h * 1.5);
            let best_effective = best_card_w.min(best_card_h * 1.5);

            if effective_size > best_effective || cols == 1 {
                best_cols = cols;
                best_card_w = card_w;
                best_card_h = card_h;
            }
        }

        let card_w = best_card_w.max(120.0);
        let card_h = best_card_h.max(80.0);
        let rows = (count + best_cols - 1) / best_cols;

        egui::ScrollArea::vertical()
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                ui.add_space(16.0);
                
                let mut iter = all_people.into_iter();
                
                for _ in 0..rows {
                    ui.horizontal(|ui| {
                        ui.add_space(16.0);
                        ui.spacing_mut().item_spacing = egui::vec2(16.0, 16.0);
                        
                        for _ in 0..best_cols {
                            if let Some((name, is_muted, is_self)) = iter.next() {
                                Self::draw_participant_card(ui, &name, is_muted, is_self, card_w, card_h);
                            } else {
                                // Boş alan bırak
                                ui.allocate_exact_size(egui::vec2(card_w, card_h), egui::Sense::hover());
                            }
                        }
                    });
                }
                ui.add_space(16.0);
            });
    }

    fn draw_participant_card(
        ui: &mut egui::Ui,
        name: &str,
        is_muted: bool,
        is_self: bool,
        cw: f32,
        ch: f32,
    ) {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(cw, ch), egui::Sense::hover());
        let painter = ui.painter();

        // Kart arka planı (yeşil border kaldırıldı, standart c_border kullanılıyor)
        painter.rect(
            rect,
            egui::Rounding::same(14.0),
            c_card(),
            egui::Stroke::new(1.0, c_border()),
        );

        let av_radius = (ch * 0.18).clamp(16.0, 40.0);
        let av_c = egui::pos2(rect.center().x, rect.min.y + ch * 0.35);
        painter.circle_filled(av_c, av_radius, if is_self { c_teal() } else { c_purple() });

        let initial = name.chars().next().unwrap_or('?').to_uppercase().next().unwrap_or('?').to_string();
        painter.text(
            av_c,
            egui::Align2::CENTER_CENTER,
            initial,
            egui::FontId::proportional(av_radius * 0.8),
            c_dark(),
        );

        let display = if is_self { format!("{} (Sen)", trunc(name, 9)) } else { trunc(name, 13) };
        painter.text(
            egui::pos2(rect.center().x, rect.min.y + ch * 0.65),
            egui::Align2::CENTER_CENTER,
            display,
            egui::FontId::proportional((ch * 0.12).clamp(11.0, 18.0)),
            c_white(),
        );

        let (mic_text, mic_col) = if is_muted { ("Sessiz", c_red()) } else { ("Ses Açık", c_gray()) };
        painter.text(
            egui::pos2(rect.center().x, rect.min.y + ch * 0.82),
            egui::Align2::CENTER_CENTER,
            mic_text,
            egui::FontId::proportional((ch * 0.1).clamp(10.0, 14.0)),
            mic_col,
        );
    }

    // ── 5. Sabit alt araç çubuğu ─────────────────────────────────────────────

    fn draw_toolbar(&mut self, ui: &mut egui::Ui) {
        let total = 160.0 + 160.0 + 80.0 + 90.0 + 36.0;
        let side  = ((ui.available_width() - total) / 2.0).max(8.0);

        ui.add_space(20.0);
        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.add_space(side);

            egui::ComboBox::from_id_source("tb_in")
                .selected_text(format!("Giriş: {}", trunc(&self.selected_input, 14)))
                .width(160.0)
                .show_ui(ui, |ui| {
                    for dev in self.input_devices.clone() {
                        ui.selectable_value(&mut self.selected_input, dev.clone(), &dev);
                    }
                });

            ui.add_space(12.0);

            egui::ComboBox::from_id_source("tb_out")
                .selected_text(format!("Çıkış: {}", trunc(&self.selected_output, 14)))
                .width(160.0)
                .show_ui(ui, |ui| {
                    for dev in self.output_devices.clone() {
                        ui.selectable_value(&mut self.selected_output, dev.clone(), &dev);
                    }
                });

            ui.add_space(12.0);

            let muted = self.is_muted.load(Ordering::Relaxed);
            if ui
                .add(
                    egui::Button::new(
                        egui::RichText::new(if muted { "Sessiz" } else { "Ses Açık" }).size(13.0),
                    )
                    .fill(if muted { egui::Color32::from_rgb(0x28, 0x0d, 0x0d) } else { c_panel() })
                    // VAD olmadığından yeşil border kaldırıldı, sessizken kırmızı yanıyor.
                    .stroke(egui::Stroke::new(1.0, if muted { c_red() } else { c_border() }))
                    .min_size(egui::vec2(80.0, 32.0))
                    .rounding(egui::Rounding::same(8.0)),
                )
                .clicked()
            {
                let new = !muted;
                self.is_muted.store(new, Ordering::Relaxed);
                let _ = self.tx_cmd.send(AppCommand::Mute(new));
            }

            ui.add_space(12.0);

            if ui
                .add(
                    egui::Button::new(
                        egui::RichText::new("Çıkış")
                            .size(14.0)
                            .color(c_white())
                            .strong(),
                    )
                    .fill(c_red())
                    .min_size(egui::vec2(90.0, 32.0))
                    .rounding(egui::Rounding::same(8.0)),
                )
                .clicked()
            {
                self.state = AppState::Menu;
                let _ = self.tx_cmd.send(AppCommand::Disconnect);
                if let Some(f) = &self.audio_running {
                    f.store(false, Ordering::Relaxed);
                }
            }
        });
    }

    // ── Oda başlatma ──────────────────────────────────────────────────────────

    fn start_room(&mut self, is_host: bool) {
        *self.public_ip.lock().unwrap()    = String::new();
        *self.participants.lock().unwrap() = Vec::new();

        let (tx_mic, rx_mic)         = tokio_mpsc::unbounded_channel();
        let (tx_speaker, rx_speaker) = std_mpsc::channel();
        let running                  = Arc::new(AtomicBool::new(true));
        self.audio_running           = Some(running.clone());

        start_audio_engine(
            self.selected_input.clone(),
            self.selected_output.clone(),
            tx_mic,
            rx_speaker,
            running,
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

        let muted = self.is_muted.load(Ordering::Relaxed);
        let _ = self.tx_cmd.send(AppCommand::Mute(muted));
    }
}