use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use tokio::sync::mpsc as tokio_mpsc;
use std::sync::mpsc as std_mpsc;

pub fn get_audio_devices() -> (Vec<String>, Vec<String>, String, String) {
    let host = cpal::default_host();
    let in_devices: Vec<String> = host.input_devices()
        .map(|d| d.map(|dev| dev.name().unwrap_or_default()).collect())
        .unwrap_or_default();
    let out_devices: Vec<String> = host.output_devices()
        .map(|d| d.map(|dev| dev.name().unwrap_or_default()).collect())
        .unwrap_or_default();
    
    let default_in = in_devices.first().cloned().unwrap_or_else(|| "Bilinmeyen".to_string());
    let default_out = out_devices.first().cloned().unwrap_or_else(|| "Bilinmeyen".to_string());

    (in_devices, out_devices, default_in, default_out)
}

pub fn start_audio_engine(
    in_dev_name: String,
    out_dev_name: String,
    tx_mic: tokio_mpsc::UnboundedSender<Vec<u8>>,
    rx_speaker: std_mpsc::Receiver<Vec<u8>>,
    is_running: Arc<AtomicBool>,
    is_muted: Arc<AtomicBool>,
    volume: Arc<Mutex<f32>>,
) {
    thread::spawn(move || {
        let host = cpal::default_host();
        
        let input_device = host.input_devices().unwrap()
            .find(|x| x.name().unwrap_or_default() == in_dev_name)
            .unwrap_or_else(|| host.default_input_device().expect("Mikrofon yok!"));
            
        let output_device = host.output_devices().unwrap()
            .find(|x| x.name().unwrap_or_default() == out_dev_name)
            .unwrap_or_else(|| host.default_output_device().expect("Hoparlör yok!"));

        let mut in_config = input_device.default_input_config().unwrap().config();
        if let Ok(mut supported) = input_device.supported_input_configs() {
            if let Some(cfg) = supported.find(|c| c.min_sample_rate().0 <= 48000 && c.max_sample_rate().0 >= 48000) {
                in_config = cfg.with_sample_rate(cpal::SampleRate(48000)).config();
            }
        }
        let in_channels = in_config.channels as usize;

        let mut out_config = output_device.default_output_config().unwrap().config();
        if let Ok(mut supported) = output_device.supported_output_configs() {
            if let Some(cfg) = supported.find(|c| c.min_sample_rate().0 <= 48000 && c.max_sample_rate().0 >= 48000) {
                out_config = cfg.with_sample_rate(cpal::SampleRate(48000)).config();
            }
        }
        let out_channels = out_config.channels as usize;

        let audio_buffer = Arc::new(Mutex::new(VecDeque::new()));
        let buffer_clone = audio_buffer.clone();

        thread::spawn(move || {
            let mut decoder = opus::Decoder::new(48000, opus::Channels::Mono).unwrap();
            let mut pcm_out = vec![0f32; 960];
            for packet in rx_speaker {
                if let Ok(len) = decoder.decode_float(&packet, &mut pcm_out, false) {
                    let mut buf = buffer_clone.lock().unwrap();
                    for &sample in &pcm_out[..len] { buf.push_back(sample); }
                }
            }
        });

        let playback_buffer = audio_buffer.clone();
        let output_stream = output_device.build_output_stream(
            &out_config,
            move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
                let vol = *volume.lock().unwrap();
                let mut buf = playback_buffer.lock().unwrap();
                for frame in data.chunks_mut(out_channels) {
                    let sample = (buf.pop_front().unwrap_or(0.0) * vol).clamp(-1.0, 1.0);
                    for channel in frame.iter_mut() { *channel = sample; }
                }
            },
            |err| eprintln!("Çalma hatası: {}", err),
            None,
        ).unwrap();

        let mut encoder = opus::Encoder::new(48000, opus::Channels::Mono, opus::Application::Voip).unwrap();
        let mut mic_pcm_buffer = Vec::new();

        let input_stream = input_device.build_input_stream(
            &in_config,
            move |data: &[f32], _: &cpal::InputCallbackInfo| {
                let muted = is_muted.load(Ordering::Relaxed);
                
                for frame in data.chunks(in_channels) {
                    let mut mono_sample = if in_channels == 2 { (frame[0] + frame[1]) / 2.0 } else { frame[0] };
                    if muted { mono_sample = 0.0; }
                    mic_pcm_buffer.push(mono_sample);
                }

                while mic_pcm_buffer.len() >= 960 {
                    let chunk: Vec<f32> = mic_pcm_buffer.drain(0..960).collect();
                    let mut out = vec![0u8; 1000];
                    if let Ok(len) = encoder.encode_float(&chunk, &mut out) {
                        out.truncate(len);
                        let _ = tx_mic.send(out);
                    }
                }
            },
            |err| eprintln!("Mikrofon hatası: {}", err),
            None,
        ).unwrap();

        output_stream.play().unwrap();
        input_stream.play().unwrap();

        while is_running.load(Ordering::Relaxed) {
            thread::sleep(Duration::from_millis(100));
        }
    });
}