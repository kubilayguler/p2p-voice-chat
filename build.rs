fn main() {
    // .env dosyasını yükle (varsa). CI ortamında environment variable olarak da gelebilir.
    let _ = dotenvy::dotenv();

    // SIGNALING_SERVER değişkenini binary'ye göm (env!("SIGNALING_SERVER") ile erişilir).
    let server = std::env::var("SIGNALING_SERVER")
        .expect("SIGNALING_SERVER .env dosyasında veya ortam değişkenlerinde tanımlı değil!");

    println!("cargo:rustc-env=SIGNALING_SERVER={}", server);

    // .env değişirse yeniden derle
    println!("cargo:rerun-if-changed=.env");
    println!("cargo:rerun-if-env-changed=SIGNALING_SERVER");
}
