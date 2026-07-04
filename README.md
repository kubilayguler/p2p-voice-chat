# Rust P2P Voice Chat - Architecture & Tech Stack Reference

This document outlines the architectural decisions, data flow, and critical code optimizations of the low-latency, decentralized (P2P), and high-performance voice chat application.

---

## 🛠 Tech Stack

*   **GUI:** `egui` & `eframe` (Immediate-mode, lightweight native UI).
*   **Asynchronous Runtime:** `tokio` (Multi-threaded, non-blocking network I/O).
*   **Audio I/O:** `cpal` (Cross-platform audio loopback & hardware device management).
*   **Audio Compression (Codec):** `opus` (VoIP optimized, low-bitrate high-quality).
*   **Signaling Layer:** Independent Rust UDP Server hosted on AWS EC2 (t2.micro/t3.micro).

---

## 📐 System Architecture & Data Flow

The application utilizes a **Signaling-Assisted UDP Hole Punching** architecture. This mechanism successfully bypasses NAT and CGN (Carrier-Grade NAT) firewalls without forcing the user to manually configure port forwarding on their router.

---

## 🚀 Son Güncellemeler ve İyileştirmeler

Projeye yapılan son güncellemeler ve eklenen özellikler:

1. **Ses Seviyesi İyileştirmeleri (%0 - %400):**
   - Ses seviyesi üstel olarak artan bir kazanç çarpanı (%400'e kadar) ile güncellendi.
   - Ses seviyesi çarpanı uygulandıktan sonra oluşabilecek ses bozulmalarını engellemek amacıyla ses örnekleri `[-1.0, 1.0]` aralığına güvenli şekilde sınırlandırıldı (`.clamp(-1.0, 1.0)`).
   - Arayüzdeki ses kaydırıcısı yüzde simgesiyle (`%`) güncellendi.

2. **Sistem Tepsisi (System Tray) & Kapatma Davranışı:**
   - Pencerenin sağ üst köşesindeki kapatma (X) butonuna tıklandığında uygulamanın tamamen kapanması yerine sistem tepsisine (system tray) gizlenmesi sağlandı.
   - Görev çubuğundaki sistem tepsisi ikonuna sağ tıklandığında açılan menüye **Gizle / Göster** ve **Çık** seçenekleri eklendi.
   - Sistem tepsisi ikonuna tıklandığında veya çift tıklandığında uygulamanın görünürlüğü geçiş yapar (gösterilir/gizlenir).
   - Menüden **Çık** seçildiğinde uygulama tamamen sonlandırılır.

3. **Mikrofon Durum Göstergesi:**
   - Odadaki katılımcıların mikrofon durumları ağ üzerinden eşzamanlı olarak senkronize edilir.
   - Mikrofonunu kapatan bir katılımcının isminin yanında kırmızı renkli `🔇 Mikrofon Kapalı` uyarısı/ikonu belirir.

4. **Otomatik Release ve Güncelleme Kontrolü:**
   - GitHub Actions entegrasyonu ile main branch'ine yapılan push'lar sonrasında otomatik release oluşturulur.
   - Uygulama içerisine sürüm kontrol etme butonu yerleştirildi.

---

## 📥 Kurulum ve Çalıştırma
1. Sağ tarafta **Releases** kısmına gidin.
2. En güncel sürümün altındaki `p2p_voice_chat.exe` dosyasını indirip çalıştırın.
3. Diğer katılımcılarla aynı oda ismini yazarak sesli sohbete bağlanın.
