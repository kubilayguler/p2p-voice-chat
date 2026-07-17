use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use tokio::sync::mpsc as tokio_mpsc;
use futures_util::StreamExt;
use reqwest::Client;
use std::env;

const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const APP_NAME: &str = "p2p_voice_chat.exe"; // Projenin ana executable dosyasının adı
const BAT_NAME: &str = "updater.bat";

#[derive(serde::Deserialize)]
pub struct UpdateResponse {
    pub version: String,
    pub download_url: String,
}

pub async fn check_for_updates() -> Option<UpdateResponse> {
    let base_url = option_env!("UPDATE_SERVER_URL").unwrap_or("http://localhost:80/update");
    let update_url = format!("{}?current_version={}", base_url, CURRENT_VERSION);
    
    let client = Client::new();
    match client.get(&update_url).send().await {
        Ok(response) => {
            if response.status().is_success() {
                if let Ok(info) = response.json::<UpdateResponse>().await {
                    // Versiyonlar farklıysa güncelle (gerçekte semver kullanılabilir ama şimdilik != yeterli)
                    if info.version != CURRENT_VERSION {
                        return Some(info);
                    }
                }
            }
        }
        Err(e) => {
            eprintln!("Güncelleme kontrolü başarısız: {}", e);
        }
    }
    None
}

pub async fn download_and_install(url: String, tx_progress: tokio_mpsc::Sender<f32>) -> Result<(), String> {
    let client = Client::new();
    let res = client.get(&url).send().await.map_err(|e| e.to_string())?;
    
    let total_size = res.content_length().unwrap_or(0);
    
    let new_exe_path = PathBuf::from(format!("{}.new", APP_NAME));
    let mut file = File::create(&new_exe_path).map_err(|e| e.to_string())?;
    
    let mut downloaded: u64 = 0;
    let mut stream = res.bytes_stream();
    
    while let Some(item) = stream.next().await {
        let chunk = item.map_err(|e| e.to_string())?;
        file.write_all(&chunk).map_err(|e| e.to_string())?;
        downloaded += chunk.len() as u64;
        
        if total_size > 0 {
            let progress = (downloaded as f32) / (total_size as f32);
            let _ = tx_progress.send(progress).await;
        }
    }
    
    // Create the batch script for replacing the executable
    create_updater_bat()?;
    
    // Spawn the batch script
    std::process::Command::new("cmd")
        .args(&["/C", BAT_NAME])
        .spawn()
        .map_err(|e| format!("Updater.bat çalıştırılamadı: {}", e))?;
        
    // Exit current process so the bat can delete and replace the exe
    std::process::exit(0);
}

fn create_updater_bat() -> Result<(), String> {
    let bat_content = format!(
        "@echo off\n\
        echo Guncelleniyor... Lutfen bekleyin.\n\
        timeout /t 2 /nobreak > NUL\n\
        del /f /q \"{app}\"\n\
        move /y \"{app}.new\" \"{app}\"\n\
        start \"\" \"{app}\"\n\
        del \"%~f0\"\n",
        app = APP_NAME
    );
    
    let mut bat_file = File::create(BAT_NAME).map_err(|e| e.to_string())?;
    bat_file.write_all(bat_content.as_bytes()).map_err(|e| e.to_string())?;
    Ok(())
}
