#![windows_subsystem = "windows"]

mod app;
mod audio;
mod network;

use app::{AppState, VoiceChatApp};
use audio::get_audio_devices;
use network::run_network_loop;

use eframe::egui;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::thread;
use tokio::sync::mpsc as tokio_mpsc;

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
    let show_hide_i = tray_icon::menu::MenuItem::with_id("show_hide", "Gizle / Göster", true, None);
    let quit_i = tray_icon::menu::MenuItem::with_id("quit", "Çık", true, None);
    let _ = tray_menu.append(&show_hide_i);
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
                rgba[idx] = 230;     // R
                rgba[idx + 1] = 50;  // G
                rgba[idx + 2] = 50;  // B
                rgba[idx + 3] = 255; // A
            }
        }
    }
    let icon = tray_icon::Icon::from_rgba(rgba, width, height).unwrap();

    let tray_icon = tray_icon::TrayIconBuilder::new()
        .with_menu(Box::new(tray_menu))
        .with_tooltip("P2P Sesli Sohbet Pro")
        .with_icon(icon)
        .build()
        .ok();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([450.0, 480.0])
            .with_close_button(true),
        ..Default::default()
    };

    eframe::run_native(
        "P2P Sesli Sohbet Pro",
        options,
        Box::new(|cc| {
            let ctx = cc.egui_ctx.clone();
            std::thread::spawn(move || {
                loop {
                    std::thread::sleep(std::time::Duration::from_millis(200));
                    ctx.request_repaint();
                }
            });

            Box::new(VoiceChatApp {
                state: AppState::Menu,
                target_ip: "bizim_oda".to_string(),
                port: "bizim_oda".to_string(),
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
                update_status: Arc::new(Mutex::new(None)),
            })
        }),
    )
}