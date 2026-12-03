//! System tray icon, context menu, and Windows SMTC media key integration.

use std::{
    ffi::c_void,
    sync::{
        Arc,
        mpsc::{self, Receiver, Sender},
    },
    time::Duration,
};

use eframe::egui;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use souvlaki::{
    MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig,
};
use tray_icon::{
    MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem},
};

#[derive(Clone, Debug)]
pub enum TrayAction {
    ToggleWindow,
    PlayPause,
    Play,
    Pause,
    Stop,
    Next,
    Prev,
    SeekTo(Duration),
    Quit,
}

pub struct SystemIntegration {
    tray: Option<TrayIcon>,
    media: Option<MediaControls>,
    pub rx: Receiver<TrayAction>,
}

/// Generates a crisp 32x32 RGBA icon (amber note badge on dark background).
pub fn generate_icon_rgba() -> (Vec<u8>, u32, u32) {
    const SIZE: u32 = 32;
    let mut rgba = vec![0_u8; (SIZE * SIZE * 4) as usize];

    for y in 0..SIZE {
        for x in 0..SIZE {
            let fx = x as f32 + 0.5 - (SIZE as f32 / 2.0);
            let fy = y as f32 + 0.5 - (SIZE as f32 / 2.0);
            let r = (fx * fx + fy * fy).sqrt();

            let idx = ((y * SIZE + x) * 4) as usize;

            if r <= 15.0 {
                // Dark rounded circle background #18181C
                let mut color = [24_u8, 24, 28, 255];

                // Subtle amber ring
                if r >= 13.0 {
                    color = [255, 204, 0, 255];
                }

                // Stylized music note / wave glyph inside
                let nx = x as i32;
                let ny = y as i32;

                // Vertical stem
                let in_stem = (18..=20).contains(&nx) && (8..=21).contains(&ny);
                // Top flag / beam
                let in_flag = (18..=23).contains(&nx)
                    && (8..=11).contains(&ny)
                    && (ny - 8) >= (nx - 21).max(0) / 2;
                // Note head (ellipse centered around 14.5, 20.5)
                let hx = (x as f32 - 14.5) / 4.2;
                let hy = (y as f32 - 20.5) / 3.2;
                let in_head = (hx * hx + hy * hy) <= 1.0;

                if in_stem || in_flag || in_head {
                    color = [255, 204, 0, 255];
                }

                rgba[idx..idx + 4].copy_from_slice(&color);
            }
        }
    }

    (rgba, SIZE, SIZE)
}

pub fn egui_app_icon() -> egui::IconData {
    let (rgba, width, height) = generate_icon_rgba();
    egui::IconData {
        rgba,
        width,
        height,
    }
}

impl SystemIntegration {
    pub fn init(cc: &eframe::CreationContext<'_>) -> Self {
        let (tx, rx) = mpsc::channel::<TrayAction>();
        let egui_ctx = cc.egui_ctx.clone();

        let tray = Self::build_tray(&tx, &egui_ctx);
        let media = Self::build_media_controls(cc, &tx, &egui_ctx);

        Self { tray, media, rx }
    }

    fn build_tray(tx: &Sender<TrayAction>, egui_ctx: &egui::Context) -> Option<TrayIcon> {
        let (rgba, w, h) = generate_icon_rgba();
        let icon = tray_icon::Icon::from_rgba(rgba, w, h).ok()?;

        let id_toggle = MenuId::new("toggle");
        let id_play_pause = MenuId::new("play_pause");
        let id_next = MenuId::new("next");
        let id_prev = MenuId::new("prev");
        let id_quit = MenuId::new("quit");

        let menu = Menu::new();
        let item_toggle = MenuItem::with_id(id_toggle.clone(), "Показать / Скрыть", true, None);
        let item_play = MenuItem::with_id(id_play_pause.clone(), "Пауза / Воспроизвести", true, None);
        let item_next = MenuItem::with_id(id_next.clone(), "Следующий трек", true, None);
        let item_prev = MenuItem::with_id(id_prev.clone(), "Предыдущий трек", true, None);
        let item_quit = MenuItem::with_id(id_quit.clone(), "Выход", true, None);

        let _ = menu.append(&item_toggle);
        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&item_play);
        let _ = menu.append(&item_next);
        let _ = menu.append(&item_prev);
        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&item_quit);

        let tx_click = tx.clone();
        let ctx_click = egui_ctx.clone();
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let _ = tx_click.send(TrayAction::ToggleWindow);
                ctx_click.request_repaint();
            }
        }));

        let tx_menu = tx.clone();
        let ctx_menu = egui_ctx.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            let action = if event.id == id_toggle {
                Some(TrayAction::ToggleWindow)
            } else if event.id == id_play_pause {
                Some(TrayAction::PlayPause)
            } else if event.id == id_next {
                Some(TrayAction::Next)
            } else if event.id == id_prev {
                Some(TrayAction::Prev)
            } else if event.id == id_quit {
                Some(TrayAction::Quit)
            } else {
                None
            };
            if let Some(action) = action {
                let _ = tx_menu.send(action);
                ctx_menu.request_repaint();
            }
        })));

        TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_tooltip("Яндекс Музыка Lite")
            .with_icon(icon)
            .build()
            .ok()
    }

    fn build_media_controls(
        cc: &eframe::CreationContext<'_>,
        tx: &Sender<TrayAction>,
        egui_ctx: &egui::Context,
    ) -> Option<MediaControls> {
        let hwnd = match cc.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(handle) => handle.hwnd.get() as *mut c_void,
            _ => return None,
        };

        let config = PlatformConfig {
            display_name: "Яндекс Музыка Lite",
            dbus_name: "ym_lite",
            hwnd: Some(hwnd),
        };

        let mut controls = MediaControls::new(config).ok()?;
        let tx = tx.clone();
        let ctx = egui_ctx.clone();
        controls
            .attach(move |event| {
                let action = match event {
                    MediaControlEvent::Play => Some(TrayAction::Play),
                    MediaControlEvent::Pause => Some(TrayAction::Pause),
                    MediaControlEvent::Toggle => Some(TrayAction::PlayPause),
                    MediaControlEvent::Next => Some(TrayAction::Next),
                    MediaControlEvent::Previous => Some(TrayAction::Prev),
                    MediaControlEvent::Stop => Some(TrayAction::Stop),
                    MediaControlEvent::SetPosition(MediaPosition(pos)) => {
                        Some(TrayAction::SeekTo(pos))
                    }
                    MediaControlEvent::Raise => Some(TrayAction::ToggleWindow),
                    MediaControlEvent::Quit => Some(TrayAction::Quit),
                    _ => None,
                };
                if let Some(action) = action {
                    let _ = tx.send(action);
                    ctx.request_repaint();
                }
            })
            .ok()?;

        Some(controls)
    }

    pub fn set_tooltip(&self, text: &str) {
        if let Some(tray) = &self.tray {
            let _ = tray.set_tooltip(Some(text));
        }
    }

    pub fn update_metadata(
        &mut self,
        title: &str,
        artist: &str,
        album: &str,
        cover_url: Option<&str>,
        duration: Option<Duration>,
    ) {
        if let Some(media) = &mut self.media {
            let _ = media.set_metadata(MediaMetadata {
                title: Some(title),
                artist: Some(artist),
                album: Some(album),
                cover_url,
                duration,
            });
        }
    }

    pub fn update_playback(&mut self, playing: bool, paused: bool, pos: Duration) {
        if let Some(media) = &mut self.media {
            let state = if !playing {
                MediaPlayback::Stopped
            } else if paused {
                MediaPlayback::Paused {
                    progress: Some(MediaPosition(pos)),
                }
            } else {
                MediaPlayback::Playing {
                    progress: Some(MediaPosition(pos)),
                }
            };
            let _ = media.set_playback(state);
        }
    }
}
