#![windows_subsystem = "windows"]

mod app;
mod audio;
mod network;

use app::{AppState, VoiceChatApp, read_saved_nick};
use audio::get_audio_devices;
use network::run_network_loop;

use eframe::egui;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use tokio::sync::mpsc as tokio_mpsc;

const WINDOW_TITLE: &str = "P2P Sesli Sohbet Pro";

/// Windows API aracılığıyla pencereyi öne getir.
/// Bu, eframe'in update() döngüsünden bağımsız çalışır.
fn bring_window_to_front() {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;

    let title: Vec<u16> = OsStr::new(WINDOW_TITLE)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    unsafe {
        let hwnd = winapi::um::winuser::FindWindowW(std::ptr::null(), title.as_ptr());
        if !hwnd.is_null() {
            // Pencereyi göster ve en öne getir
            winapi::um::winuser::ShowWindow(hwnd, winapi::um::winuser::SW_RESTORE);
            winapi::um::winuser::SetForegroundWindow(hwnd);
        }
    }
}

fn main() -> eframe::Result<()> {
    let (tx_cmd, rx_cmd) = tokio_mpsc::unbounded_channel();
    let participants = Arc::new(Mutex::new(Vec::new()));
    let public_ip = Arc::new(Mutex::new(String::new()));

    let network_participants = participants.clone();
    let network_public_ip = public_ip.clone();

    let (in_devices, out_devices, default_in, default_out) = get_audio_devices();

    thread::spawn(|| {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            run_network_loop(rx_cmd, network_participants, network_public_ip).await;
        });
    });

    let tray_menu = tray_icon::menu::Menu::new();
    let show_i = tray_icon::menu::MenuItem::with_id("show_hide", "Göster", true, None);
    let quit_i = tray_icon::menu::MenuItem::with_id("quit", "Çık", true, None);
    let _ = tray_menu.append(&show_i);
    let _ = tray_menu.append(&tray_icon::menu::PredefinedMenuItem::separator());
    let _ = tray_menu.append(&quit_i);

    let width = 32;
    let height = 32;
    let mut rgba = vec![0u8; (width * height * 4) as usize];
    for y in 0..height {
        for x in 0..width {
            let dx = x as f32 - 16.0;
            let dy = y as f32 - 16.0;
            let dist = (dx * dx + dy * dy).sqrt();
            if dist < 12.0 {
                let idx = ((y * width + x) * 4) as usize;
                rgba[idx] = 230;
                rgba[idx + 1] = 50;
                rgba[idx + 2] = 50;
                rgba[idx + 3] = 255;
            }
        }
    }
    let icon = tray_icon::Icon::from_rgba(rgba, width, height).unwrap();

    let tray_icon = tray_icon::TrayIconBuilder::new()
        .with_menu(Box::new(tray_menu))
        .with_tooltip(WINDOW_TITLE)
        .with_icon(icon)
        .build()
        .ok();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([450.0, 500.0])
            .with_close_button(true),
        ..Default::default()
    };

    eframe::run_native(
        WINDOW_TITLE,
        options,
        Box::new(|cc| {
            let ctx = cc.egui_ctx.clone();
            let show_request = Arc::new(AtomicBool::new(false));
            let show_request_bg = show_request.clone();

            // Arka plan thread'i: tepsi olaylarını dinler.
            // WinAPI ile pencereyi hemen gösterir (eframe uyurken de çalışır),
            // aynı zamanda show_request bayrağı ile eframe state'ini senkronize eder.
            thread::spawn(move || {
                loop {
                    thread::sleep(std::time::Duration::from_millis(50));

                    // Menü olaylarını oku (sağ tık menüsü)
                    if let Ok(event) = tray_icon::menu::MenuEvent::receiver().try_recv() {
                        match event.id.as_ref() {
                            "quit" => std::process::exit(0),
                            "show_hide" => {
                                bring_window_to_front();
                                show_request_bg.store(true, Ordering::SeqCst);
                                ctx.request_repaint();
                            }
                            _ => {}
                        }
                    }

                    // Simge tıklama olayları — sadece ÇİFT sol tık gösterir
                    if let Ok(event) = tray_icon::TrayIconEvent::receiver().try_recv() {
                        if let tray_icon::TrayIconEvent::DoubleClick {
                            button: tray_icon::MouseButton::Left, ..
                        } = event
                        {
                            bring_window_to_front();
                            show_request_bg.store(true, Ordering::SeqCst);
                            ctx.request_repaint();
                        }
                    }
                }
            });

            // Kaydedilmiş nick'e göre başlangıç state'ini belirle:
            // Nick varsa → direkt Menu, yoksa → NickEntry (ilk çalıştırma)
            let saved_nick = read_saved_nick();
            let (initial_state, initial_nick) = match saved_nick {
                Some(nick) => (AppState::Menu, nick),
                None => (AppState::NickEntry, String::new()),
            };

            Box::new(VoiceChatApp {
                state: initial_state,
                nick: initial_nick,
                nick_input: String::new(),
                target_ip: String::new(),
                port: String::new(),
                tx_cmd,
                is_muted: Arc::new(AtomicBool::new(false)),
                volume: Arc::new(Mutex::new(1.0)),
                audio_running: None,
                input_devices: in_devices,
                output_devices: out_devices,
                selected_input: default_in,
                selected_output: default_out,
                participants,
                public_ip,
                is_visible: true,
                is_exiting: false,
                tray_icon,
                show_request,
            })
        }),
    )
}