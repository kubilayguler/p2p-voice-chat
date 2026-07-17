fn main() {
    // .env dosyasını yükle (varsa). CI ortamında environment variable olarak da gelebilir.
    let _ = dotenvy::dotenv();

    // SIGNALING_SERVER değişkenini binary'ye göm
    let server = std::env::var("SIGNALING_SERVER")
        .unwrap_or_else(|_| "52.59.232.233:5555".to_string());
    println!("cargo:rustc-env=SIGNALING_SERVER={}", server);

    // UPDATE_SERVER_URL değişkenini binary'ye göm
    let update_url = std::env::var("UPDATE_SERVER_URL")
        .unwrap_or_else(|_| "http://52.59.232.233:80/update".to_string());
    println!("cargo:rustc-env=UPDATE_SERVER_URL={}", update_url);

    // .env değişirse yeniden derle
    println!("cargo:rerun-if-changed=.env");
    println!("cargo:rerun-if-env-changed=SIGNALING_SERVER");
    println!("cargo:rerun-if-env-changed=UPDATE_SERVER_URL");
}
