//! Dedicated low-CPU audio playback engine built on rodio + symphonia.

use std::{
    io::Cursor,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread,
    time::Duration,
};

use aes::{Aes128, Aes192, Aes256};
use ctr::{
    Ctr128BE,
    cipher::{KeyIvInit as _, StreamCipher as _},
};
use eframe::egui;
use rodio::{Decoder, DeviceSinkBuilder, MixerDeviceSink, Player};

#[derive(Debug)]
pub enum AudioCommand {
    PlayBytes {
        track_id: String,
        bytes: Vec<u8>,
        decryption_key: Option<String>,
        hint: String,
        volume: f32,
    },
    Pause,
    Resume,
    Stop,
    SetVolume(f32),
    Seek(Duration),
    Shutdown,
}

#[derive(Clone, Debug)]
pub enum AudioEvent {
    Started { track_id: String },
    TrackFinished { track_id: String },
    Error { track_id: String, message: String },
}

#[derive(Clone)]
pub struct AudioShared {
    pub is_playing: Arc<AtomicBool>,
    pub is_paused: Arc<AtomicBool>,
    pub position_ms: Arc<AtomicU64>,
}

impl AudioShared {
    fn new() -> Self {
        Self {
            is_playing: Arc::new(AtomicBool::new(false)),
            is_paused: Arc::new(AtomicBool::new(false)),
            position_ms: Arc::new(AtomicU64::new(0)),
        }
    }
}

pub struct AudioHandle {
    tx: Sender<AudioCommand>,
    pub events: Receiver<AudioEvent>,
    pub shared: AudioShared,
}

impl AudioHandle {
    pub fn spawn(egui_ctx: egui::Context) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel::<AudioCommand>();
        let (evt_tx, evt_rx) = mpsc::channel::<AudioEvent>();
        let shared = AudioShared::new();
        let shared_clone = shared.clone();

        thread::Builder::new()
            .name("ym-audio".to_owned())
            .spawn(move || audio_loop(cmd_rx, evt_tx, shared_clone, egui_ctx))
            .expect("failed to spawn audio thread");

        Self {
            tx: cmd_tx,
            events: evt_rx,
            shared,
        }
    }

    pub fn send(&self, cmd: AudioCommand) {
        let _ = self.tx.send(cmd);
    }

    pub fn pos(&self) -> Duration {
        Duration::from_millis(self.shared.position_ms.load(Ordering::Relaxed))
    }

    pub fn is_playing(&self) -> bool {
        self.shared.is_playing.load(Ordering::Relaxed)
    }

    pub fn is_paused(&self) -> bool {
        self.shared.is_paused.load(Ordering::Relaxed)
    }
}

fn audio_loop(
    cmd_rx: Receiver<AudioCommand>,
    evt_tx: Sender<AudioEvent>,
    shared: AudioShared,
    egui_ctx: egui::Context,
) {
    let mut device_sink: Option<MixerDeviceSink> = None;
    let mut player: Option<Player> = None;
    let mut current_track_id: Option<String> = None;

    loop {
        let actively_playing = shared.is_playing.load(Ordering::Relaxed)
            && !shared.is_paused.load(Ordering::Relaxed);

        // When paused or idle, block completely so CPU usage is 0%.
        let msg = if actively_playing {
            match cmd_rx.recv_timeout(Duration::from_millis(250)) {
                Ok(cmd) => Some(cmd),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => break,
            }
        } else {
            match cmd_rx.recv() {
                Ok(cmd) => Some(cmd),
                Err(_) => break,
            }
        };

        if let Some(cmd) = msg {
            match cmd {
                AudioCommand::PlayBytes {
                    track_id,
                    mut bytes,
                    decryption_key,
                    hint,
                    volume,
                } => {
                    if let Some(p) = &player {
                        p.stop();
                    }
                    shared.is_playing.store(false, Ordering::Relaxed);
                    shared.is_paused.store(false, Ordering::Relaxed);
                    shared.position_ms.store(0, Ordering::Relaxed);

                    if let Some(key) = decryption_key.as_deref()
                        && let Err(err) = decrypt_in_place(&mut bytes, key)
                    {
                        let _ = evt_tx.send(AudioEvent::Error {
                            track_id,
                            message: err,
                        });
                        egui_ctx.request_repaint();
                        continue;
                    }

                    if device_sink.is_none() {
                        match DeviceSinkBuilder::open_default_sink() {
                            Ok(sink) => {
                                let p = Player::connect_new(sink.mixer());
                                device_sink = Some(sink);
                                player = Some(p);
                            }
                            Err(err) => {
                                let _ = evt_tx.send(AudioEvent::Error {
                                    track_id,
                                    message: format!("Аудиоустройство недоступно: {err}"),
                                });
                                egui_ctx.request_repaint();
                                continue;
                            }
                        }
                    }

                    let byte_len = bytes.len() as u64;
                    let shared_bytes: Arc<[u8]> = Arc::from(bytes);
                    let mut builder = Decoder::builder()
                        .with_data(Cursor::new(shared_bytes))
                        .with_byte_len(byte_len)
                        .with_seekable(true);
                    if !hint.is_empty() {
                        builder = builder.with_hint(&hint);
                    }

                    match builder.build() {
                        Ok(source) => {
                            if let Some(sink) = &device_sink {
                                let p = Player::connect_new(sink.mixer());
                                p.set_volume(volume.clamp(0.0, 1.0));
                                p.append(source);
                                p.play();
                                player = Some(p);
                                current_track_id = Some(track_id.clone());
                                shared.is_playing.store(true, Ordering::Relaxed);
                                shared.is_paused.store(false, Ordering::Relaxed);
                                let _ = evt_tx.send(AudioEvent::Started { track_id });
                                egui_ctx.request_repaint();
                            }
                        }
                        Err(err) => {
                            let _ = evt_tx.send(AudioEvent::Error {
                                track_id,
                                message: format!("Ошибка декодирования ({hint}): {err}"),
                            });
                            egui_ctx.request_repaint();
                        }
                    }
                }
                AudioCommand::Pause => {
                    if let Some(p) = &player {
                        p.pause();
                        shared.is_paused.store(true, Ordering::Relaxed);
                        egui_ctx.request_repaint();
                    }
                }
                AudioCommand::Resume => {
                    if let Some(p) = &player {
                        p.play();
                        shared.is_paused.store(false, Ordering::Relaxed);
                        egui_ctx.request_repaint();
                    }
                }
                AudioCommand::Stop => {
                    if let Some(p) = player.take() {
                        p.stop();
                    }
                    current_track_id = None;
                    shared.is_playing.store(false, Ordering::Relaxed);
                    shared.is_paused.store(false, Ordering::Relaxed);
                    shared.position_ms.store(0, Ordering::Relaxed);
                    egui_ctx.request_repaint();
                }
                AudioCommand::SetVolume(vol) => {
                    if let Some(p) = &player {
                        p.set_volume(vol.clamp(0.0, 1.0));
                    }
                }
                AudioCommand::Seek(pos) => {
                    if let Some(p) = &player {
                        if p.try_seek(pos).is_ok() {
                            shared
                                .position_ms
                                .store(pos.as_millis() as u64, Ordering::Relaxed);
                            egui_ctx.request_repaint();
                        }
                    }
                }
                AudioCommand::Shutdown => break,
            }
        }

        if let Some(p) = &player
            && shared.is_playing.load(Ordering::Relaxed)
        {
            if p.empty() {
                shared.is_playing.store(false, Ordering::Relaxed);
                shared.is_paused.store(false, Ordering::Relaxed);
                shared.position_ms.store(0, Ordering::Relaxed);
                if let Some(track_id) = current_track_id.take() {
                    let _ = evt_tx.send(AudioEvent::TrackFinished { track_id });
                    egui_ctx.request_repaint();
                }
                player = None;
            } else if !shared.is_paused.load(Ordering::Relaxed) {
                let pos = p.get_pos().as_millis() as u64;
                shared.position_ms.store(pos, Ordering::Relaxed);
            }
        }
    }
}

fn decrypt_in_place(bytes: &mut [u8], encoded_key: &str) -> Result<(), String> {
    let key = hex::decode(encoded_key.trim())
        .map_err(|_| "Некорректный ключ расшифровки трека".to_owned())?;
    let iv = [0_u8; 16];
    match key.len() {
        16 => {
            let mut cipher = Ctr128BE::<Aes128>::new_from_slices(&key, &iv)
                .map_err(|_| "Ошибка инициализации AES-128".to_owned())?;
            cipher.apply_keystream(bytes);
        }
        24 => {
            let mut cipher = Ctr128BE::<Aes192>::new_from_slices(&key, &iv)
                .map_err(|_| "Ошибка инициализации AES-192".to_owned())?;
            cipher.apply_keystream(bytes);
        }
        32 => {
            let mut cipher = Ctr128BE::<Aes256>::new_from_slices(&key, &iv)
                .map_err(|_| "Ошибка инициализации AES-256".to_owned())?;
            cipher.apply_keystream(bytes);
        }
        _ => return Err("Неподдерживаемая длина ключа AES".to_owned()),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::decrypt_in_place;

    #[test]
    fn aes_ctr_roundtrip_aes128() {
        let key_hex = "00112233445566778899aabbccddeeff";
        let original = b"hello yandex music lossless stream!".to_vec();
        let mut buf = original.clone();
        decrypt_in_place(&mut buf, key_hex).unwrap();
        assert_ne!(buf, original);
        decrypt_in_place(&mut buf, key_hex).unwrap();
        assert_eq!(buf, original);
    }

    #[test]
    fn rejects_bad_key_length() {
        let mut buf = vec![1, 2, 3, 4];
        assert!(decrypt_in_place(&mut buf, "deadbeef").is_err());
    }
}
