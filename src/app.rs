//! Premium AMOLED Obsidian UI, custom window chrome, ambient glow, and tray logic.

use std::time::Duration;

use eframe::egui::{self, Color32, CursorIcon, Pos2, Rect, RichText, Sense, Stroke, Vec2};

use crate::{
    audio::{AudioCommand, AudioEvent, AudioHandle},
    config::{AppConfig, QualityPreset},
    icons,
    theme::{
        self, ACCENT_GOLD, ACCENT_GOLD_SOFT, BG_CARD, BG_CARD_ACTIVE, BG_CARD_HOVER, BG_OBSIDIAN,
        BG_SURFACE, BORDER_SUBTLE, CoverCache, TEXT_DIM, TEXT_MUTED, TEXT_PRIMARY,
    },
    tray::{SystemIntegration, TrayAction},
    win_opt,
    yandex::{
        ApiCommand, ApiEvent, PlaylistSummary, StationSummary, TrackItem, YandexHandle,
    },
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Wave,
    Liked,
    Playlists,
    Search,
    Queue,
    Settings,
}

enum AuthState {
    Checking,
    LoggedOut {
        manual_token: String,
        error: Option<String>,
    },
    WaitingCode {
        user_code: String,
        verification_url: String,
    },
    Ready {
        display_name: String,
    },
}

/// Lightweight transient pill shown above the player dock (volume, seek, like...).
struct Toast {
    text: String,
    until: f64,
}

pub struct YmLiteApp {
    config: AppConfig,
    audio: AudioHandle,
    api: YandexHandle,
    sys: SystemIntegration,

    auth: AuthState,
    tab: Tab,
    status_msg: Option<String>,

    stations: Vec<StationSummary>,
    active_station: (String, String, String),
    wave_tracks: Vec<TrackItem>,
    liked_tracks: Vec<TrackItem>,
    playlists: Vec<PlaylistSummary>,
    opened_playlist: Option<(String, Vec<TrackItem>)>,
    search_query: String,
    search_results: Vec<TrackItem>,

    queue: Vec<TrackItem>,
    queue_index: Option<usize>,
    playing_from_wave: bool,

    current_track: Option<TrackItem>,
    current_quality_badge: String,
    current_cover: Option<egui::TextureHandle>,
    cover_cache: CoverCache,
    ambient_color: Color32,
    target_ambient_color: Color32,

    loading_track_id: Option<String>,
    seek_drag_secs: Option<f32>,
    volume_before_mute: f32,
    toast: Option<Toast>,

    window_visible: bool,
    force_quit: bool,
}

impl YmLiteApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::apply_premium_theme(&cc.egui_ctx);

        let config = AppConfig::load();
        win_opt::set_gaming_priority(config.gaming_priority);
        let volume_before_mute = if config.volume > 0.01 {
            config.volume
        } else {
            0.8
        };

        let audio = AudioHandle::spawn(cc.egui_ctx.clone());
        let api = YandexHandle::spawn(cc.egui_ctx.clone());
        let sys = SystemIntegration::init(cc);

        api.send(ApiCommand::RestoreSession);

        Self {
            config,
            audio,
            api,
            sys,
            auth: AuthState::Checking,
            tab: Tab::Wave,
            status_msg: None,
            stations: Vec::new(),
            active_station: (
                "user".to_owned(),
                "onyourwave".to_owned(),
                "Моя волна".to_owned(),
            ),
            wave_tracks: Vec::new(),
            liked_tracks: Vec::new(),
            playlists: Vec::new(),
            opened_playlist: None,
            search_query: String::new(),
            search_results: Vec::new(),
            queue: Vec::new(),
            queue_index: None,
            playing_from_wave: false,
            current_track: None,
            current_quality_badge: String::new(),
            current_cover: None,
            cover_cache: CoverCache::default(),
            ambient_color: ACCENT_GOLD,
            target_ambient_color: ACCENT_GOLD,
            loading_track_id: None,
            seek_drag_secs: None,
            volume_before_mute,
            toast: None,
            window_visible: true,
            force_quit: false,
        }
    }

    fn process_events(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested()) && !self.force_quit {
            if self.config.minimize_to_tray {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.hide_to_tray(ctx);
            } else {
                self.audio.send(AudioCommand::Shutdown);
            }
        }

        while let Ok(action) = self.sys.rx.try_recv() {
            match action {
                TrayAction::ToggleWindow => {
                    if self.window_visible {
                        self.hide_to_tray(ctx);
                    } else {
                        self.show_from_tray(ctx);
                    }
                }
                TrayAction::PlayPause => self.toggle_play_pause(),
                TrayAction::Play => {
                    if self.audio.is_paused() {
                        self.audio.send(AudioCommand::Resume);
                        self.sync_media_playback();
                    }
                }
                TrayAction::Pause => {
                    if self.audio.is_playing() && !self.audio.is_paused() {
                        self.audio.send(AudioCommand::Pause);
                        self.sync_media_playback();
                    }
                }
                TrayAction::Stop => {
                    self.audio.send(AudioCommand::Stop);
                    self.sync_media_playback();
                }
                TrayAction::Next => self.play_next(),
                TrayAction::Prev => self.play_prev(),
                TrayAction::SeekTo(pos) => {
                    self.audio.send(AudioCommand::Seek(pos));
                    self.sync_media_playback();
                }
                TrayAction::Quit => {
                    self.force_quit = true;
                    self.audio.send(AudioCommand::Shutdown);
                    ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
                }
            }
        }

        while let Ok(evt) = self.audio.events.try_recv() {
            match evt {
                AudioEvent::Started { track_id } => {
                    if self.current_track.as_ref().is_some_and(|t| t.id == track_id) {
                        self.loading_track_id = None;
                        self.sync_media_playback();
                    }
                }
                AudioEvent::TrackFinished { track_id } => {
                    if self.current_track.as_ref().is_some_and(|t| t.id == track_id) {
                        self.play_next();
                    }
                }
                AudioEvent::Error { track_id, message } => {
                    self.loading_track_id = None;
                    if self.config.quality == QualityPreset::Lossless
                        && let Some(track) = self.current_track.clone()
                        && track.id == track_id
                    {
                        self.status_msg = Some("Переключаю трек на MP3/AAC...".to_owned());
                        self.api.send(ApiCommand::FetchTrackAudio {
                            track,
                            quality: QualityPreset::Balanced,
                        });
                    } else {
                        self.status_msg = Some(message);
                    }
                }
            }
        }

        while let Ok(evt) = self.api.rx.try_recv() {
            match evt {
                ApiEvent::SessionRestored { display_name } => {
                    self.auth = AuthState::Ready { display_name };
                    self.status_msg = None;
                }
                ApiEvent::LoggedOut => {
                    self.auth = AuthState::LoggedOut {
                        manual_token: String::new(),
                        error: None,
                    };
                    self.wave_tracks.clear();
                    self.liked_tracks.clear();
                    self.playlists.clear();
                    self.search_results.clear();
                    self.queue.clear();
                    self.cover_cache.clear();
                    self.current_track = None;
                    self.current_cover = None;
                    self.target_ambient_color = ACCENT_GOLD;
                    self.audio.send(AudioCommand::Stop);
                }
                ApiEvent::AuthCode {
                    user_code,
                    verification_url,
                } => {
                    self.auth = AuthState::WaitingCode {
                        user_code,
                        verification_url,
                    };
                }
                ApiEvent::AuthFailed(err) => {
                    self.auth = AuthState::LoggedOut {
                        manual_token: String::new(),
                        error: Some(err),
                    };
                }
                ApiEvent::StationsLoaded(stations) => {
                    self.stations = stations;
                }
                ApiEvent::WaveLoaded { tracks, append } => {
                    if append {
                        let existing: std::collections::HashSet<_> =
                            self.wave_tracks.iter().map(|t| t.id.clone()).collect();
                        let fresh: Vec<_> = tracks
                            .into_iter()
                            .filter(|t| !existing.contains(&t.id))
                            .collect();
                        if self.playing_from_wave {
                            self.queue.extend(fresh.clone());
                        }
                        self.wave_tracks.extend(fresh);
                    } else {
                        self.wave_tracks = tracks;
                    }
                    self.status_msg = None;
                }
                ApiEvent::LikedLoaded(tracks) => {
                    self.liked_tracks = tracks;
                    self.status_msg = None;
                }
                ApiEvent::PlaylistsLoaded(playlists) => {
                    self.playlists = playlists;
                    self.status_msg = None;
                }
                ApiEvent::PlaylistTracksLoaded { title, tracks } => {
                    self.opened_playlist = Some((title, tracks));
                    self.status_msg = None;
                }
                ApiEvent::SearchLoaded(tracks) => {
                    self.search_results = tracks;
                    self.status_msg = None;
                }
                ApiEvent::LikeUpdated { track_id, liked } => {
                    update_like_in_vec(&mut self.wave_tracks, &track_id, liked);
                    update_like_in_vec(&mut self.liked_tracks, &track_id, liked);
                    update_like_in_vec(&mut self.search_results, &track_id, liked);
                    update_like_in_vec(&mut self.queue, &track_id, liked);
                    if let Some((_, tracks)) = &mut self.opened_playlist {
                        update_like_in_vec(tracks, &track_id, liked);
                    }
                    if let Some(track) = &mut self.current_track
                        && track.id == track_id
                    {
                        track.liked = liked;
                    }
                }
                ApiEvent::CoverLoaded { url, bytes } => {
                    self.cover_cache.insert_bytes(ctx, url, &bytes);
                }
                ApiEvent::TrackAudioReady {
                    track,
                    bytes,
                    decryption_key,
                    hint,
                    quality_badge,
                    cover_bytes,
                } => {
                    let is_expected = self
                        .current_track
                        .as_ref()
                        .is_some_and(|t| t.id == track.id);
                    if !is_expected {
                        continue;
                    }

                    self.current_quality_badge = quality_badge;
                    if let Some(raw) = cover_bytes {
                        if let Some((tex, accent)) = decode_cover_with_accent(ctx, &raw) {
                            self.current_cover = Some(tex);
                            self.target_ambient_color = accent;
                        }
                    } else {
                        self.target_ambient_color = ACCENT_GOLD;
                    }

                    let tooltip = format!("{} — {}", track.artists, track.title);
                    self.sys.set_tooltip(&tooltip);
                    self.sys.update_metadata(
                        &track.title,
                        &track.artists,
                        &track.album,
                        track.cover_url.as_deref(),
                        Some(Duration::from_millis(track.duration_ms)),
                    );

                    self.audio.send(AudioCommand::PlayBytes {
                        track_id: track.id,
                        bytes,
                        decryption_key,
                        hint,
                        volume: self.config.volume,
                    });
                }
                ApiEvent::TrackAudioFailed {
                    track_id,
                    was_lossless,
                    message,
                } => {
                    self.loading_track_id = None;
                    if was_lossless
                        && let Some(track) = self.current_track.clone()
                        && track.id == track_id
                    {
                        self.status_msg = Some("FLAC недоступен, пробую MP3/AAC...".to_owned());
                        self.api.send(ApiCommand::FetchTrackAudio {
                            track,
                            quality: QualityPreset::Balanced,
                        });
                    } else {
                        self.status_msg = Some(message);
                    }
                }
                ApiEvent::Error(msg) => {
                    self.status_msg = Some(msg);
                }
            }
        }
    }

    fn hide_to_tray(&mut self, ctx: &egui::Context) {
        self.window_visible = false;
        ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Visible(false));
        win_opt::trim_working_set();
    }

    fn show_from_tray(&mut self, ctx: &egui::Context) {
        self.window_visible = true;
        ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd_to(
            egui::ViewportId::ROOT,
            egui::ViewportCommand::Minimized(false),
        );
        ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Focus);
        ctx.request_repaint();
    }

    fn sync_media_playback(&mut self) {
        self.sys.update_playback(
            self.audio.is_playing(),
            self.audio.is_paused(),
            self.audio.pos(),
        );
    }

    fn start_queue(&mut self, tracks: Vec<TrackItem>, index: usize, from_wave: bool) {
        if tracks.is_empty() || index >= tracks.len() {
            return;
        }
        self.queue = tracks;
        self.queue_index = Some(index);
        self.playing_from_wave = from_wave;
        self.play_queue_index(index);
    }

    fn play_queue_index(&mut self, index: usize) {
        let Some(track) = self.queue.get(index).cloned() else {
            return;
        };
        self.queue_index = Some(index);
        self.current_track = Some(track.clone());
        self.loading_track_id = Some(track.id.clone());
        if let Some(entry) = track
            .cover_url
            .as_deref()
            .and_then(|u| self.cover_cache.get(u))
        {
            self.current_cover = Some(entry.texture.clone());
            self.target_ambient_color = entry.accent;
        } else {
            self.current_cover = None;
        }
        self.seek_drag_secs = None;
        self.status_msg = None;

        self.api.send(ApiCommand::FetchTrackAudio {
            track,
            quality: self.config.quality,
        });

        if self.playing_from_wave && index + 2 >= self.queue.len() {
            let tail = self.queue.last().map(TrackItem::api_track_id);
            self.api.send(ApiCommand::LoadWave {
                station_kind: self.active_station.0.clone(),
                station_tag: self.active_station.1.clone(),
                queue_tail: tail,
                append: true,
            });
        }
    }

    fn toggle_play_pause(&mut self) {
        if self.audio.is_playing() {
            if self.audio.is_paused() {
                self.audio.send(AudioCommand::Resume);
            } else {
                self.audio.send(AudioCommand::Pause);
            }
            self.sync_media_playback();
        } else if let Some(idx) = self.queue_index {
            self.play_queue_index(idx);
        } else if !self.wave_tracks.is_empty() {
            self.start_queue(self.wave_tracks.clone(), 0, true);
        }
    }

    fn play_next(&mut self) {
        let Some(idx) = self.queue_index else {
            return;
        };
        if idx + 1 < self.queue.len() {
            self.play_queue_index(idx + 1);
        } else if self.playing_from_wave {
            let tail = self.queue.last().map(TrackItem::api_track_id);
            self.api.send(ApiCommand::LoadWave {
                station_kind: self.active_station.0.clone(),
                station_tag: self.active_station.1.clone(),
                queue_tail: tail,
                append: true,
            });
        }
    }

    fn play_prev(&mut self) {
        if self.audio.pos() > Duration::from_secs(4) {
            self.audio.send(AudioCommand::Seek(Duration::ZERO));
            self.sync_media_playback();
            return;
        }
        if let Some(idx) = self.queue_index
            && idx > 0
        {
            self.play_queue_index(idx - 1);
        }
    }

    /// In-window player shortcuts. Ignored while a text field has focus so typing never
    /// triggers playback actions.
    fn handle_hotkeys(&mut self, ctx: &egui::Context) {
        if ctx.text_edit_focused() || !matches!(&self.auth, AuthState::Ready { .. }) {
            return;
        }

        let (toggle, seek, next, prev, volume, mute, like, escape, tab) = ctx.input_mut(|i| {
            let next = i.consume_key(egui::Modifiers::CTRL, egui::Key::ArrowRight);
            let prev = i.consume_key(egui::Modifiers::CTRL, egui::Key::ArrowLeft);

            // Check the more specific Shift combo before the plain arrows.
            let long_fwd = i.consume_key(egui::Modifiers::SHIFT, egui::Key::ArrowRight);
            let long_back = i.consume_key(egui::Modifiers::SHIFT, egui::Key::ArrowLeft);
            let fwd = i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight);
            let back = i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft);
            let seek = if long_fwd {
                Some(30.0)
            } else if long_back {
                Some(-30.0)
            } else if fwd {
                Some(5.0)
            } else if back {
                Some(-5.0)
            } else {
                None
            };

            let volume = if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) {
                Some(0.05)
            } else if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) {
                Some(-0.05)
            } else {
                None
            };

            let toggle = i.consume_key(egui::Modifiers::NONE, egui::Key::Space);
            let mute = i.consume_key(egui::Modifiers::NONE, egui::Key::M);
            let like = i.consume_key(egui::Modifiers::NONE, egui::Key::L);
            let escape = i.consume_key(egui::Modifiers::NONE, egui::Key::Escape);

            let mut tab = None;
            for (idx, key) in [
                egui::Key::Num1,
                egui::Key::Num2,
                egui::Key::Num3,
                egui::Key::Num4,
                egui::Key::Num5,
                egui::Key::Num6,
            ]
            .into_iter()
            .enumerate()
            {
                if i.consume_key(egui::Modifiers::NONE, key) {
                    tab = Some(match idx {
                        0 => Tab::Wave,
                        1 => Tab::Liked,
                        2 => Tab::Playlists,
                        3 => Tab::Search,
                        4 => Tab::Queue,
                        _ => Tab::Settings,
                    });
                }
            }

            (toggle, seek, next, prev, volume, mute, like, escape, tab)
        });

        if let Some(delta) = seek {
            self.seek_by(ctx, delta);
        }
        if next {
            self.play_next();
        }
        if prev {
            self.play_prev();
        }
        if let Some(delta) = volume {
            self.nudge_volume(ctx, delta);
        }
        if mute {
            self.toggle_mute(ctx);
        }
        if like {
            self.toggle_like_current(ctx);
        }
        if toggle {
            self.toggle_play_pause();
        }
        if escape {
            if self.opened_playlist.is_some() {
                self.opened_playlist = None;
                self.show_toast(ctx, "Назад к плейлистам");
            } else if self.tab == Tab::Search
                && (!self.search_query.is_empty() || !self.search_results.is_empty())
            {
                self.search_query.clear();
                self.search_results.clear();
                self.show_toast(ctx, "Поиск очищен");
            }
        }
        if let Some(tab) = tab {
            self.tab = tab;
        }
    }

    fn seek_by(&mut self, ctx: &egui::Context, delta: f32) {
        if !self.audio.is_playing() {
            return;
        }
        let Some(track) = &self.current_track else {
            return;
        };
        let total = (track.duration_ms as f32 / 1000.0).max(1.0);
        let current = self
            .seek_drag_secs
            .unwrap_or_else(|| self.audio.pos().as_secs_f32());
        let target = (current + delta).clamp(0.0, total);

        self.seek_drag_secs = None;
        self.audio
            .send(AudioCommand::Seek(Duration::from_secs_f32(target)));
        self.sync_media_playback();

        let arrow = if delta >= 0.0 { "→" } else { "←" };
        self.show_toast(ctx, format!("{arrow} {}", format_secs(target)));
    }

    fn nudge_volume(&mut self, ctx: &egui::Context, delta: f32) {
        self.apply_volume(ctx, self.config.volume + delta);
    }

    fn apply_volume(&mut self, ctx: &egui::Context, volume: f32) {
        self.config.volume = volume.clamp(0.0, 1.0);
        if self.config.volume > 0.01 {
            self.volume_before_mute = self.config.volume;
        }
        self.audio.send(AudioCommand::SetVolume(self.config.volume));
        self.config.save();
        self.show_toast(ctx, volume_label(self.config.volume));
    }

    fn toggle_mute(&mut self, ctx: &egui::Context) {
        if self.config.volume > 0.01 {
            self.volume_before_mute = self.config.volume;
            self.apply_volume(ctx, 0.0);
        } else {
            let restore = self.volume_before_mute.clamp(0.05, 1.0);
            self.apply_volume(ctx, restore);
        }
    }

    fn toggle_like_current(&mut self, ctx: &egui::Context) {
        let Some(track) = self.current_track.clone() else {
            self.show_toast(ctx, "Нет активного трека");
            return;
        };
        let like = !track.liked;
        self.api.send(ApiCommand::ToggleLike {
            track_id: track.id.clone(),
            like,
        });
        // Optimistic UI: the API worker confirms via `LikeUpdated` later.
        if let Some(current) = &mut self.current_track {
            current.liked = like;
        }
        self.show_toast(
            ctx,
            if like {
                "Добавлено в любимые"
            } else {
                "Убрано из любимых"
            },
        );
    }

    fn show_toast(&mut self, ctx: &egui::Context, text: impl Into<String>) {
        self.toast = Some(Toast {
            text: text.into(),
            until: ctx.input(|i| i.time) + 1.6,
        });
    }

    fn render_toast(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        let Some(toast) = self.toast.as_ref() else {
            return;
        };
        if now >= toast.until {
            self.toast = None;
            return;
        }

        // Fade out over the last 300 ms.
        let alpha = ((toast.until - now) / 0.3).clamp(0.0, 1.0) as f32;
        let text = toast.text.clone();
        let fill = Color32::from_rgba_unmultiplied(26, 26, 34, (240.0 * alpha) as u8);
        let stroke = Stroke::new(
            1.0,
            Color32::from_rgba_unmultiplied(255, 255, 255, (36.0 * alpha) as u8),
        );

        egui::Area::new(egui::Id::unique("ym_toast"))
            .order(egui::Order::Tooltip)
            .interactable(false)
            .anchor(egui::Align2::CENTER_BOTTOM, egui::vec2(0.0, -150.0))
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(fill)
                    .stroke(stroke)
                    .corner_radius(12.0)
                    .inner_margin(egui::Margin::symmetric(12, 6))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(text)
                                .size(11.5)
                                .strong()
                                .color(TEXT_PRIMARY.gamma_multiply(alpha)),
                        );
                    });
            });

        ctx.request_repaint_after(Duration::from_millis(33));
    }

    fn render_titlebar(&mut self, ui: &mut egui::Ui, user_badge: Option<&str>) {
        let bar_h = 38.0;
        let (bar_rect, bar_resp) = ui.allocate_exact_size(
            Vec2::new(ui.available_width(), bar_h),
            Sense::click_and_drag(),
        );

        // Subtle dark glass top bar with bottom hairline
        ui.painter().rect_filled(bar_rect, 0.0, BG_SURFACE);
        ui.painter().line_segment(
            [bar_rect.left_bottom(), bar_rect.right_bottom()],
            Stroke::new(1.0, BORDER_SUBTLE),
        );

        let mut controls_left = bar_rect.right() - 8.0;
        let btn_size = Vec2::new(26.0, 24.0);
        let btn_y = bar_rect.center().y;

        // Close button
        controls_left -= btn_size.x;
        let close_rect = Rect::from_min_size(Pos2::new(controls_left, btn_y - btn_size.y * 0.5), btn_size);
        let close_resp = ui.interact(close_rect, ui.scope_id().with("tb_close"), Sense::click());
        if close_resp.hovered() {
            ui.painter()
                .rect_filled(close_rect, 6.0, Color32::from_rgb(165, 38, 46));
        }
        icons::paint_close(
            ui.painter(),
            close_rect.center(),
            13.0,
            if close_resp.hovered() {
                Color32::WHITE
            } else {
                TEXT_MUTED
            },
        );
        if close_resp.clicked() {
            if self.config.minimize_to_tray {
                self.hide_to_tray(ui.ctx());
            } else {
                self.force_quit = true;
                self.audio.send(AudioCommand::Shutdown);
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }

        // Minimize button
        controls_left -= btn_size.x + 2.0;
        let min_rect = Rect::from_min_size(Pos2::new(controls_left, btn_y - btn_size.y * 0.5), btn_size);
        let min_resp = ui.interact(min_rect, ui.scope_id().with("tb_min"), Sense::click());
        if min_resp.hovered() {
            ui.painter().rect_filled(min_rect, 6.0, BG_CARD_HOVER);
        }
        icons::paint_minimize(
            ui.painter(),
            min_rect.center(),
            13.0,
            if min_resp.hovered() {
                Color32::WHITE
            } else {
                TEXT_MUTED
            },
        );
        if min_resp.clicked() {
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        }

        // Minimize-to-tray button
        controls_left -= btn_size.x + 2.0;
        let tray_rect = Rect::from_min_size(Pos2::new(controls_left, btn_y - btn_size.y * 0.5), btn_size);
        let tray_resp = ui
            .interact(tray_rect, ui.scope_id().with("tb_tray"), Sense::click())
            .on_hover_text("Свернуть в трей (0% GPU/CPU)");
        if tray_resp.hovered() {
            ui.painter().rect_filled(tray_rect, 6.0, BG_CARD_HOVER);
        }
        icons::paint_tray_down(
            ui.painter(),
            tray_rect.center(),
            13.0,
            if tray_resp.hovered() {
                ACCENT_GOLD
            } else {
                TEXT_MUTED
            },
        );
        if tray_resp.clicked() {
            self.hide_to_tray(ui.ctx());
        }

        // Quality pill button
        let q_label = match self.config.quality {
            QualityPreset::Balanced => "MP3/AAC",
            QualityPreset::Lossless => "FLAC",
        };
        let q_w = if self.config.quality == QualityPreset::Lossless {
            48.0
        } else {
            64.0
        };
        controls_left -= q_w + 8.0;
        let q_rect = Rect::from_min_size(
            Pos2::new(controls_left, btn_y - 10.5),
            Vec2::new(q_w, 21.0),
        );
        let q_resp = ui
            .interact(q_rect, ui.scope_id().with("tb_qual"), Sense::click())
            .on_hover_text("Переключить качество аудио");
        let q_bg = if self.config.quality == QualityPreset::Lossless {
            Color32::from_rgba_unmultiplied(255, 204, 0, 28)
        } else {
            BG_CARD
        };
        let q_border = if q_resp.hovered() || self.config.quality == QualityPreset::Lossless {
            ACCENT_GOLD
        } else {
            BORDER_SUBTLE
        };
        ui.painter().rect(
            q_rect,
            10.5,
            q_bg,
            Stroke::new(1.0, q_border),
            egui::StrokeKind::Inside,
        );
        ui.painter().text(
            q_rect.center(),
            egui::Align2::CENTER_CENTER,
            q_label,
            egui::FontId::proportional(10.5),
            if self.config.quality == QualityPreset::Lossless {
                ACCENT_GOLD
            } else {
                TEXT_MUTED
            },
        );
        if q_resp.clicked() {
            self.config.quality = match self.config.quality {
                QualityPreset::Balanced => QualityPreset::Lossless,
                QualityPreset::Lossless => QualityPreset::Balanced,
            };
            self.config.save();
        }

        // Left branding + user badge
        let mut left_x = bar_rect.left() + 14.0;
        let dot_center = Pos2::new(left_x + 4.0, btn_y);
        let actively_playing = self.audio.is_playing() && !self.audio.is_paused();
        if actively_playing {
            // Soft sonar ring: the little "live" dot breathes while audio plays.
            let pulse = ((ui.input(|i| i.time) * 3.2).sin() as f32 * 0.5 + 0.5).clamp(0.0, 1.0);
            ui.painter().circle_stroke(
                dot_center,
                7.4 + pulse * 2.6,
                Stroke::new(
                    1.0,
                    Color32::from_rgba_unmultiplied(
                        self.ambient_color.r(),
                        self.ambient_color.g(),
                        self.ambient_color.b(),
                        (80.0 * (1.0 - pulse)) as u8,
                    ),
                ),
            );
        }
        ui.painter().circle_filled(
            dot_center,
            7.0,
            Color32::from_rgba_unmultiplied(
                self.ambient_color.r(),
                self.ambient_color.g(),
                self.ambient_color.b(),
                45,
            ),
        );
        ui.painter().circle_filled(dot_center, 3.6, self.ambient_color);
        left_x += 16.0;

        let brand_galley = ui.painter().layout_no_wrap(
            "Яндекс Музыка".to_owned(),
            egui::FontId::proportional(13.0),
            TEXT_PRIMARY,
        );
        let brand_w = brand_galley.size().x;
        ui.painter().galley(
            Pos2::new(left_x, btn_y - brand_galley.size().y * 0.5),
            brand_galley,
            TEXT_PRIMARY,
        );
        left_x += brand_w + 6.0;

        // LITE pill
        let lite_rect = Rect::from_min_size(Pos2::new(left_x, btn_y - 8.5), Vec2::new(32.0, 17.0));
        ui.painter().rect_filled(
            lite_rect,
            5.0,
            Color32::from_rgba_unmultiplied(255, 204, 0, 30),
        );
        ui.painter().text(
            lite_rect.center(),
            egui::Align2::CENTER_CENTER,
            "LITE",
            egui::FontId::proportional(9.5),
            ACCENT_GOLD,
        );
        left_x += 40.0;

        if let Some(name) = user_badge
            && left_x + 40.0 < controls_left
        {
            let max_w = (controls_left - left_x - 8.0).max(20.0);
            let galley = ui.painter().layout(
                name.to_owned(),
                egui::FontId::proportional(11.5),
                TEXT_MUTED,
                max_w,
            );
            let clip_rect = Rect::from_min_max(
                Pos2::new(left_x, bar_rect.top()),
                Pos2::new(controls_left - 6.0, bar_rect.bottom()),
            );
            ui.painter()
                .with_clip_rect(clip_rect)
                .galley(Pos2::new(left_x, btn_y - galley.size().y * 0.5), galley, TEXT_MUTED);
        }

        // Drag window from empty area of titlebar
        if bar_resp.drag_started_by(egui::PointerButton::Primary)
            && let Some(pos) = ui.ctx().pointer_latest_pos()
            && pos.x < controls_left
        {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
    }

    fn render_login(&mut self, ui: &mut egui::Ui) {
        let full_rect = ui.max_rect();
        theme::paint_radial_glow(
            ui.painter(),
            Pos2::new(full_rect.center().x, full_rect.top() + 130.0),
            210.0,
            ACCENT_GOLD,
            34,
        );

        ui.vertical_centered(|ui| {
            ui.add_space(54.0);

            // Emblem badge
            let (badge_rect, _) = ui.allocate_exact_size(Vec2::splat(64.0), Sense::hover());
            theme::paint_radial_glow(ui.painter(), badge_rect.center(), 46.0, ACCENT_GOLD, 42);
            ui.painter().rect(
                badge_rect,
                16.0,
                BG_CARD,
                Stroke::new(1.2, Color32::from_rgba_unmultiplied(255, 204, 0, 120)),
                egui::StrokeKind::Inside,
            );
            icons::paint_music_note(ui.painter(), badge_rect.center(), 30.0, ACCENT_GOLD);

            ui.add_space(18.0);
            ui.label(
                RichText::new("Яндекс Музыка Lite")
                    .size(23.0)
                    .strong()
                    .color(TEXT_PRIMARY),
            );
            ui.add_space(6.0);
            ui.label(
                RichText::new("Сверхлёгкий нативный клиент на Rust для игр")
                    .size(13.0)
                    .color(TEXT_MUTED),
            );
            ui.add_space(30.0);

            match &mut self.auth {
                AuthState::Checking => {
                    let (sp_rect, _) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
                    icons::paint_spinner(
                        ui.painter(),
                        sp_rect.center(),
                        11.0,
                        ui.input(|i| i.time),
                        ACCENT_GOLD,
                    );
                    ui.ctx().request_repaint_after(Duration::from_millis(33));
                    ui.add_space(8.0);
                    ui.label(RichText::new("Проверяю сохранённую сессию...").color(TEXT_MUTED));
                }
                AuthState::LoggedOut {
                    manual_token,
                    error,
                } => {
                    if let Some(err) = error {
                        egui::Frame::new()
                            .fill(Color32::from_rgba_unmultiplied(220, 60, 60, 28))
                            .stroke(Stroke::new(
                                1.0,
                                Color32::from_rgba_unmultiplied(220, 60, 60, 90),
                            ))
                            .corner_radius(8.0)
                            .inner_margin(10.0)
                            .show(ui, |ui| {
                                ui.label(RichText::new(err.as_str()).size(12.0).color(Color32::LIGHT_RED));
                            });
                        ui.add_space(14.0);
                    }

                    let login_btn = egui::Button::new(
                        RichText::new("Войти через Яндекс")
                            .size(14.5)
                            .strong()
                            .color(Color32::BLACK),
                    )
                    .fill(ACCENT_GOLD)
                    .stroke(Stroke::NONE)
                    .corner_radius(10.0)
                    .min_size(Vec2::new(250.0, 42.0));

                    if ui.add(login_btn).clicked() {
                        self.api.send(ApiCommand::StartDeviceAuth);
                    }

                    ui.add_space(26.0);
                    ui.collapsing(
                        RichText::new("Вход по OAuth-токену вручную")
                            .size(12.0)
                            .color(TEXT_MUTED),
                        |ui| {
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                ui.add(
                                    egui::TextEdit::singleline(manual_token)
                                        .password(true)
                                        .hint_text("OAuth-токен...")
                                        .desired_width(210.0),
                                );
                                if ui.button("Войти").clicked() {
                                    let tok = manual_token.clone();
                                    self.api.send(ApiCommand::LoginWithToken(tok));
                                }
                            });
                        },
                    );
                }
                AuthState::WaitingCode {
                    user_code,
                    verification_url,
                } => {
                    let url = verification_url.clone();
                    let code = user_code.clone();

                    egui::Frame::new()
                        .fill(BG_CARD)
                        .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                        .corner_radius(12.0)
                        .inner_margin(18.0)
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new("1. Подтвердите вход в браузере")
                                    .size(13.0)
                                    .color(TEXT_MUTED),
                            );
                            ui.add_space(8.0);
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("Открыть ya.ru/device")
                                            .strong()
                                            .color(Color32::BLACK),
                                    )
                                    .fill(ACCENT_GOLD)
                                    .stroke(Stroke::NONE)
                                    .corner_radius(8.0)
                                    .min_size(Vec2::new(200.0, 34.0)),
                                )
                                .clicked()
                            {
                                ui.ctx().open_url(egui::OpenUrl::new_tab(url.clone()));
                            }
                            ui.add_space(16.0);
                            ui.label(
                                RichText::new("2. Введите код:")
                                    .size(13.0)
                                    .color(TEXT_MUTED),
                            );
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(&code)
                                        .size(26.0)
                                        .strong()
                                        .monospace()
                                        .color(ACCENT_GOLD),
                                );
                                if ui.button("Копировать").clicked() {
                                    ui.ctx().copy_text(code);
                                }
                            });
                            ui.add_space(12.0);
                            ui.horizontal(|ui| {
                                let (sp_rect, _) =
                                    ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                                icons::paint_spinner(
                                    ui.painter(),
                                    sp_rect.center(),
                                    6.5,
                                    ui.input(|i| i.time),
                                    ACCENT_GOLD,
                                );
                                ui.ctx().request_repaint_after(Duration::from_millis(33));
                                ui.label(
                                    RichText::new("Ожидаем подтверждения...")
                                        .size(12.0)
                                        .color(TEXT_MUTED),
                                );
                            });
                        });

                    ui.add_space(14.0);
                    if ui.button("Отмена").clicked() {
                        self.api.send(ApiCommand::CancelAuth);
                        self.auth = AuthState::LoggedOut {
                            manual_token: String::new(),
                            error: None,
                        };
                    }
                }
                AuthState::Ready { .. } => {}
            }
        });
    }

    fn render_main_ui(&mut self, ui: &mut egui::Ui, display_name: String) {
        self.render_titlebar(ui, Some(&display_name));

        // Navigation pill bar
        egui::Panel::top("nav_bar")
            .frame(
                egui::Frame::new()
                    .fill(BG_OBSIDIAN)
                    .inner_margin(egui::Margin::symmetric(12, 8)),
            )
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                    self.nav_pill(ui, Tab::Wave, "Волна");
                    if self.nav_pill(ui, Tab::Liked, "Любимые") && self.liked_tracks.is_empty() {
                        self.api.send(ApiCommand::LoadLikedTracks);
                    }
                    if self.nav_pill(ui, Tab::Playlists, "Плейлисты") && self.playlists.is_empty() {
                        self.api.send(ApiCommand::LoadPlaylists);
                    }
                    self.nav_pill(ui, Tab::Search, "Поиск");
                    self.nav_pill(ui, Tab::Queue, "Очередь");
                    self.nav_pill(ui, Tab::Settings, "Опции");
                });
            });

        // Bottom glass-dark player dock
        egui::Panel::bottom("player_dock")
            .frame(
                egui::Frame::new()
                    .fill(BG_SURFACE)
                    .inner_margin(egui::Margin::symmetric(14, 12)),
            )
            .show(ui, |ui| {
                self.render_player_dock(ui);
            });

        // Center content
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(BG_OBSIDIAN)
                    .inner_margin(egui::Margin::symmetric(12, 4)),
            )
            .show(ui, |ui| {
                // Soft ambient glow in top-right of central canvas
                let canvas = ui.max_rect();
                theme::paint_radial_glow(
                    ui.painter(),
                    Pos2::new(canvas.right() - 40.0, canvas.top() + 40.0),
                    210.0,
                    self.ambient_color,
                    24,
                );

                if let Some(msg) = &self.status_msg {
                    egui::Frame::new()
                        .fill(Color32::from_rgba_unmultiplied(
                            self.ambient_color.r(),
                            self.ambient_color.g(),
                            self.ambient_color.b(),
                            22,
                        ))
                        .stroke(Stroke::new(
                            1.0,
                            Color32::from_rgba_unmultiplied(
                                self.ambient_color.r(),
                                self.ambient_color.g(),
                                self.ambient_color.b(),
                                80,
                            ),
                        ))
                        .corner_radius(8.0)
                        .inner_margin(egui::Margin::symmetric(10, 5))
                        .show(ui, |ui| {
                            ui.label(RichText::new(msg).size(11.5).color(self.ambient_color));
                        });
                    ui.add_space(6.0);
                }

                match self.tab {
                    Tab::Wave => self.render_wave_tab(ui),
                    Tab::Liked => self.render_liked_tab(ui),
                    Tab::Playlists => self.render_playlists_tab(ui),
                    Tab::Search => self.render_search_tab(ui),
                    Tab::Queue => self.render_queue_tab(ui),
                    Tab::Settings => self.render_settings_tab(ui),
                }
            });
    }

    fn nav_pill(&mut self, ui: &mut egui::Ui, tab: Tab, label: &str) -> bool {
        let selected = self.tab == tab;
        let fill = if selected {
            ACCENT_GOLD
        } else {
            BG_CARD
        };
        let stroke = if selected {
            Stroke::NONE
        } else {
            Stroke::new(1.0, BORDER_SUBTLE)
        };
        let text = if selected {
            RichText::new(label).size(12.0).strong().color(Color32::BLACK)
        } else {
            RichText::new(label).size(12.0).color(TEXT_MUTED)
        };
        let btn = egui::Button::new(text)
            .fill(fill)
            .stroke(stroke)
            .corner_radius(14.0);
        let shortcut = match tab {
            Tab::Wave => "1",
            Tab::Liked => "2",
            Tab::Playlists => "3",
            Tab::Search => "4",
            Tab::Queue => "5",
            Tab::Settings => "6",
        };
        let resp = ui
            .add(btn)
            .on_hover_text(format!("{label} · {shortcut}"))
            .on_hover_cursor(CursorIcon::PointingHand);
        if resp.clicked() {
            self.tab = tab;
            return true;
        }
        false
    }

    fn render_wave_tab(&mut self, ui: &mut egui::Ui) {
        // Premium Wave Hero Card
        let hero_rect_id = ui.available_rect_before_wrap();
        let hero_frame = egui::Frame::new()
            .fill(BG_CARD)
            .stroke(Stroke::new(
                1.0,
                Color32::from_rgba_unmultiplied(
                    self.ambient_color.r(),
                    self.ambient_color.g(),
                    self.ambient_color.b(),
                    55,
                ),
            ))
            .corner_radius(12.0)
            .inner_margin(12.0);

        let _ = hero_rect_id;
        hero_frame.show(ui, |ui| {
            let r = ui.max_rect();
            theme::paint_vertical_gradient(
                ui.painter(),
                r,
                Color32::from_rgba_unmultiplied(
                    self.ambient_color.r(),
                    self.ambient_color.g(),
                    self.ambient_color.b(),
                    22,
                ),
                Color32::TRANSPARENT,
            );

            ui.horizontal(|ui| {
                // Mini animated visualizer badge
                let (eq_rect, _) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::hover());
                ui.painter().rect_filled(
                    eq_rect,
                    9.0,
                    Color32::from_rgba_unmultiplied(
                        self.ambient_color.r(),
                        self.ambient_color.g(),
                        self.ambient_color.b(),
                        32,
                    ),
                );
                let is_wave_active = self.playing_from_wave
                    && self.audio.is_playing()
                    && !self.audio.is_paused();
                icons::paint_eq_bars(
                    ui.painter(),
                    eq_rect.shrink(6.0),
                    ui.input(|i| i.time),
                    is_wave_active,
                    self.ambient_color,
                );

                ui.vertical(|ui| {
                    ui.label(
                        RichText::new(&self.active_station.2)
                            .size(16.0)
                            .strong()
                            .color(TEXT_PRIMARY),
                    );
                    ui.label(
                        RichText::new("Бесконечный поток под твой вкус")
                            .size(11.5)
                            .color(TEXT_MUTED),
                    );
                });

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if !self.wave_tracks.is_empty() {
                        let cta = egui::Button::new(
                            RichText::new("Слушать")
                                .size(12.5)
                                .strong()
                                .color(Color32::BLACK),
                        )
                        .fill(ACCENT_GOLD)
                        .stroke(Stroke::NONE)
                        .corner_radius(16.0)
                        .min_size(Vec2::new(82.0, 30.0));
                        if ui.add(cta).clicked() {
                            self.start_queue(self.wave_tracks.clone(), 0, true);
                        }
                    }
                    if ui
                        .add(
                            egui::Button::new(RichText::new("↻").size(14.0).color(TEXT_MUTED))
                                .fill(BG_SURFACE)
                                .corner_radius(15.0)
                                .min_size(Vec2::splat(30.0)),
                        )
                        .on_hover_text("Обновить волну")
                        .clicked()
                    {
                        self.api.send(ApiCommand::LoadWave {
                            station_kind: self.active_station.0.clone(),
                            station_tag: self.active_station.1.clone(),
                            queue_tail: None,
                            append: false,
                        });
                    }
                });
            });
        });

        if !self.stations.is_empty() {
            ui.add_space(8.0);
            egui::ScrollArea::horizontal()
                .id_salt("stations_strip")
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let stations = self.stations.clone();
                        for st in stations {
                            let active = self.active_station.0 == st.kind
                                && self.active_station.1 == st.tag;
                            let btn = egui::Button::new(
                                RichText::new(&st.name).size(11.5).color(if active {
                                    ACCENT_GOLD
                                } else {
                                    TEXT_MUTED
                                }),
                            )
                            .fill(if active { BG_CARD_ACTIVE } else { BG_SURFACE })
                            .stroke(Stroke::new(
                                1.0,
                                if active { ACCENT_GOLD } else { BORDER_SUBTLE },
                            ))
                            .corner_radius(12.0);
                            if ui.add(btn).clicked() {
                                self.active_station = (st.kind.clone(), st.tag.clone(), st.name);
                                self.api.send(ApiCommand::LoadWave {
                                    station_kind: st.kind,
                                    station_tag: st.tag,
                                    queue_tail: None,
                                    append: false,
                                });
                            }
                        }
                    });
                });
        }

        ui.add_space(8.0);
        let tracks = self.wave_tracks.clone();
        self.render_track_list(
            ui,
            "wave_list",
            &tracks,
            true,
            ("Волна пока пуста", "Нажмите «Слушать», чтобы начать поток"),
        );
    }

    fn render_liked_tab(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("Мне нравится • {}", self.liked_tracks.len()))
                    .size(15.0)
                    .strong()
                    .color(TEXT_PRIMARY),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Обновить").clicked() {
                    self.api.send(ApiCommand::LoadLikedTracks);
                }
                if !self.liked_tracks.is_empty()
                    && ui
                        .add(
                            egui::Button::new(
                                RichText::new("Играть всё")
                                    .size(12.0)
                                    .strong()
                                    .color(Color32::BLACK),
                            )
                            .fill(ACCENT_GOLD)
                            .stroke(Stroke::NONE)
                            .corner_radius(14.0),
                        )
                        .clicked()
                {
                    self.start_queue(self.liked_tracks.clone(), 0, false);
                }
            });
        });
        ui.add_space(8.0);
        let tracks = self.liked_tracks.clone();
        self.render_track_list(
            ui,
            "liked_list",
            &tracks,
            false,
            ("Нет любимых треков", "Ставьте ♥ — и они появятся здесь"),
        );
    }

    fn render_playlists_tab(&mut self, ui: &mut egui::Ui) {
        if let Some((title, tracks)) = self.opened_playlist.clone() {
            ui.horizontal(|ui| {
                if ui.button("← Назад").clicked() {
                    self.opened_playlist = None;
                    return;
                }
                ui.label(RichText::new(&title).size(15.0).strong().color(TEXT_PRIMARY));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if !tracks.is_empty()
                        && ui
                            .add(
                                egui::Button::new(
                                    RichText::new("Играть")
                                        .size(12.0)
                                        .strong()
                                        .color(Color32::BLACK),
                                )
                                .fill(ACCENT_GOLD)
                                .stroke(Stroke::NONE)
                                .corner_radius(14.0),
                            )
                            .clicked()
                    {
                        self.start_queue(tracks.clone(), 0, false);
                    }
                });
            });
            ui.add_space(8.0);
            self.render_track_list(
                ui,
                "playlist_tracks",
                &tracks,
                false,
                ("В плейлисте пока пусто", "Добавьте треки в Яндекс Музыке"),
            );
            return;
        }

        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Мои плейлисты")
                    .size(15.0)
                    .strong()
                    .color(TEXT_PRIMARY),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Обновить").clicked() {
                    self.api.send(ApiCommand::LoadPlaylists);
                }
            });
        });
        ui.add_space(8.0);

        egui::ScrollArea::vertical()
            .id_salt("playlists_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for pl in &self.playlists {
                    let desired = Vec2::new(ui.available_width(), 54.0);
                    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());
                    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
                    let bg = if resp.hovered() {
                        BG_CARD_HOVER
                    } else {
                        BG_CARD
                    };
                    ui.painter().rect(
                        rect,
                        10.0,
                        bg,
                        Stroke::new(1.0, BORDER_SUBTLE),
                        egui::StrokeKind::Inside,
                    );

                    // Left note badge
                    let icon_rect =
                        Rect::from_min_size(rect.min + Vec2::new(10.0, 9.0), Vec2::splat(36.0));
                    ui.painter().rect_filled(icon_rect, 8.0, BG_SURFACE);
                    icons::paint_music_note(ui.painter(), icon_rect.center(), 18.0, ACCENT_GOLD);

                    let text_x = icon_rect.right() + 12.0;
                    ui.painter().text(
                        Pos2::new(text_x, rect.top() + 12.0),
                        egui::Align2::LEFT_TOP,
                        &pl.title,
                        egui::FontId::proportional(13.5),
                        TEXT_PRIMARY,
                    );
                    ui.painter().text(
                        Pos2::new(text_x, rect.top() + 31.0),
                        egui::Align2::LEFT_TOP,
                        format!("{} треков", pl.track_count),
                        egui::FontId::proportional(11.5),
                        TEXT_MUTED,
                    );
                    ui.painter().text(
                        Pos2::new(rect.right() - 14.0, rect.center().y),
                        egui::Align2::RIGHT_CENTER,
                        "›",
                        egui::FontId::proportional(18.0),
                        TEXT_MUTED,
                    );

                    if resp.clicked() {
                        self.status_msg = Some("Загружаю плейлист...".to_owned());
                        self.api.send(ApiCommand::LoadPlaylistTracks {
                            owner: pl.owner.clone(),
                            kind: pl.kind.clone(),
                            title: pl.title.clone(),
                        });
                    }
                    ui.add_space(5.0);
                }
            });
    }

    fn render_search_tab(&mut self, ui: &mut egui::Ui) {
        egui::Frame::new()
            .fill(BG_CARD)
            .stroke(Stroke::new(1.0, BORDER_SUBTLE))
            .corner_radius(10.0)
            .inner_margin(egui::Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.search_query)
                            .frame(egui::Frame::new())
                            .hint_text("Поиск трека или исполнителя...")
                            .desired_width(ui.available_width() - 68.0),
                    );
                    let enter = (resp.has_focus() || resp.lost_focus())
                        && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        self.search_query.clear();
                        self.search_results.clear();
                        resp.surrender_focus();
                        self.show_toast(ui.ctx(), "Поиск очищен");
                    }
                    if (ui
                        .add(
                            egui::Button::new(
                                RichText::new("Найти")
                                    .size(12.0)
                                    .strong()
                                    .color(Color32::BLACK),
                            )
                            .fill(ACCENT_GOLD)
                            .stroke(Stroke::NONE)
                            .corner_radius(8.0),
                        )
                        .clicked()
                        || enter)
                        && !self.search_query.trim().is_empty()
                    {
                        self.status_msg = Some("Ищу...".to_owned());
                        self.api
                            .send(ApiCommand::Search(self.search_query.clone()));
                    }
                });
            });
        ui.add_space(8.0);
        let tracks = self.search_results.clone();
        self.render_track_list(
            ui,
            "search_list",
            &tracks,
            false,
            ("Начните поиск", "Введите название трека или исполнителя"),
        );
    }

    fn render_queue_tab(&mut self, ui: &mut egui::Ui) {
        ui.label(
            RichText::new(format!("Очередь • {}", self.queue.len()))
                .size(15.0)
                .strong()
                .color(TEXT_PRIMARY),
        );
        ui.add_space(8.0);
        let tracks = self.queue.clone();
        self.render_track_list(
            ui,
            "queue_list",
            &tracks,
            self.playing_from_wave,
            ("Очередь пуста", "Включите «Мою волну» или выберите трек"),
        );
    }

    fn render_settings_tab(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical()
            .id_salt("settings_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.label(
                    RichText::new("Оптимизация для игр и интерфейс")
                        .size(15.0)
                        .strong()
                        .color(TEXT_PRIMARY),
                );
                ui.add_space(10.0);

                let mut changed = false;
                egui::Frame::new()
                    .fill(BG_CARD)
                    .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                    .corner_radius(10.0)
                    .inner_margin(12.0)
                    .show(ui, |ui| {
                        if ui
                            .checkbox(
                                &mut self.config.minimize_to_tray,
                                "Сворачивать в трей при закрытии окна",
                            )
                            .changed()
                        {
                            changed = true;
                        }
                        ui.add_space(4.0);
                        if ui
                            .checkbox(
                                &mut self.config.gaming_priority,
                                "Игровой режим: низкий приоритет CPU (BelowNormal)",
                            )
                            .changed()
                        {
                            win_opt::set_gaming_priority(self.config.gaming_priority);
                            changed = true;
                        }
                    });

                ui.add_space(10.0);
                egui::Frame::new()
                    .fill(BG_CARD)
                    .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                    .corner_radius(10.0)
                    .inner_margin(12.0)
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new("Качество аудиопотока")
                                .size(13.0)
                                .strong()
                                .color(TEXT_PRIMARY),
                        );
                        ui.add_space(6.0);
                        if ui
                            .radio_value(
                                &mut self.config.quality,
                                QualityPreset::Balanced,
                                "Эконом (MP3 / AAC — минимум ОЗУ и трафика)",
                            )
                            .changed()
                        {
                            changed = true;
                        }
                        if ui
                            .radio_value(
                                &mut self.config.quality,
                                QualityPreset::Lossless,
                                "Максимум (FLAC Lossless)",
                            )
                            .changed()
                        {
                            changed = true;
                        }
                    });

                ui.add_space(10.0);
                egui::Frame::new()
                    .fill(BG_CARD)
                    .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                    .corner_radius(10.0)
                    .inner_margin(12.0)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("Горячие клавиши")
                                    .size(13.0)
                                    .strong()
                                    .color(TEXT_PRIMARY),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.label(
                                        RichText::new("в активном окне")
                                            .size(10.5)
                                            .color(TEXT_DIM),
                                    );
                                },
                            );
                        });
                        ui.add_space(8.0);
                        egui::Grid::new("hotkeys_grid")
                            .num_columns(2)
                            .spacing([12.0, 7.0])
                            .show(ui, |ui| {
                                hotkey_row(ui, &["Пробел"], "Пуск / пауза");
                                hotkey_row(ui, &["←", "→"], "Перемотка на 5 секунд");
                                hotkey_row(ui, &["Shift", "←", "→"], "Перемотка на 30 секунд");
                                hotkey_row(
                                    ui,
                                    &["Ctrl", "←", "→"],
                                    "Предыдущий / следующий трек",
                                );
                                hotkey_row(ui, &["↑", "↓"], "Громкость ± 5 %");
                                hotkey_row(ui, &["M"], "Выключить / вернуть звук");
                                hotkey_row(ui, &["L"], "Лайк текущего трека");
                                hotkey_row(ui, &["1", "…", "6"], "Переключение вкладок");
                                hotkey_row(ui, &["Esc"], "Назад / очистить поиск");
                            });
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new(
                                "Медиа-клавиши клавиатуры работают глобально, даже в игре.",
                            )
                            .size(10.5)
                            .color(TEXT_DIM),
                        );
                    });

                if changed {
                    self.config.save();
                }

                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui.button("Сжать память сейчас").clicked() {
                        win_opt::trim_working_set();
                        self.status_msg = Some("Рабочий набор памяти сжат".to_owned());
                    }
                    if ui.button("Выйти из аккаунта").clicked() {
                        self.api.send(ApiCommand::Logout);
                    }
                    if ui
                        .button(RichText::new("Выход").color(Color32::LIGHT_RED))
                        .clicked()
                    {
                        self.force_quit = true;
                        self.audio.send(AudioCommand::Shutdown);
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });
            });
    }

    fn render_track_list(
        &mut self,
        ui: &mut egui::Ui,
        salt: &str,
        tracks: &[TrackItem],
        is_wave: bool,
        empty: (&str, &str),
    ) {
        if tracks.is_empty() {
            render_empty_state(ui, empty.0, empty.1);
            return;
        }

        let row_h = 54.0;
        let time = ui.input(|i| i.time);
        let mut covers_requested_this_frame = 0_u8;

        egui::ScrollArea::vertical()
            .id_salt(salt)
            .auto_shrink([false, false])
            .show_rows(ui, row_h, tracks.len(), |ui, row_range| {
                for idx in row_range {
                    let track = &tracks[idx];
                    let is_current = self
                        .current_track
                        .as_ref()
                        .is_some_and(|t| t.id == track.id);
                    let is_loading = self
                        .loading_track_id
                        .as_ref()
                        .is_some_and(|id| id == &track.id);
                    let is_actively_playing =
                        is_current && self.audio.is_playing() && !self.audio.is_paused();

                    let row_w = ui.available_width();
                    let (row_rect, row_resp) =
                        ui.allocate_exact_size(Vec2::new(row_w, row_h - 4.0), Sense::click());
                    let row_resp = row_resp.on_hover_cursor(CursorIcon::PointingHand);

                    let bg = if is_current {
                        BG_CARD_ACTIVE
                    } else if row_resp.hovered() {
                        BG_CARD_HOVER
                    } else {
                        BG_CARD
                    };
                    let stroke = if is_current {
                        Stroke::new(
                            1.0,
                            Color32::from_rgba_unmultiplied(
                                self.ambient_color.r(),
                                self.ambient_color.g(),
                                self.ambient_color.b(),
                                110,
                            ),
                        )
                    } else if row_resp.hovered() {
                        Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 24))
                    } else {
                        Stroke::new(1.0, BORDER_SUBTLE)
                    };

                    ui.painter().rect(
                        row_rect,
                        9.0,
                        bg,
                        stroke,
                        egui::StrokeKind::Inside,
                    );

                    // Left active accent bar
                    if is_current {
                        let accent_bar = Rect::from_min_size(
                            Pos2::new(row_rect.left() + 1.5, row_rect.top() + 8.0),
                            Vec2::new(2.5, row_rect.height() - 16.0),
                        );
                        ui.painter().rect_filled(accent_bar, 1.5, self.ambient_color);
                    }

                    // Cover thumbnail (36x36)
                    let thumb_rect = Rect::from_min_size(
                        Pos2::new(row_rect.left() + 10.0, row_rect.center().y - 18.0),
                        Vec2::splat(36.0),
                    );
                    if let Some(url) = &track.cover_url {
                        if let Some(entry) = self.cover_cache.get(url) {
                            ui.painter().image(
                                entry.texture.id(),
                                thumb_rect,
                                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                Color32::WHITE,
                            );
                        } else {
                            ui.painter().rect_filled(thumb_rect, 6.0, BG_SURFACE);
                            icons::paint_music_note(
                                ui.painter(),
                                thumb_rect.center(),
                                16.0,
                                TEXT_DIM,
                            );
                            if covers_requested_this_frame < 2 && self.cover_cache.should_fetch(url)
                            {
                                covers_requested_this_frame += 1;
                                self.api.send(ApiCommand::FetchCover(url.clone()));
                            }
                        }
                    } else {
                        ui.painter().rect_filled(thumb_rect, 6.0, BG_SURFACE);
                        icons::paint_music_note(ui.painter(), thumb_rect.center(), 16.0, TEXT_DIM);
                    }

                    // Active/hover overlay on cover thumb
                    if is_loading {
                        ui.painter().rect_filled(
                            thumb_rect,
                            6.0,
                            Color32::from_rgba_unmultiplied(0, 0, 0, 165),
                        );
                        icons::paint_spinner(
                            ui.painter(),
                            thumb_rect.center(),
                            8.0,
                            time,
                            ACCENT_GOLD,
                        );
                    } else if is_current {
                        ui.painter().rect_filled(
                            thumb_rect,
                            6.0,
                            Color32::from_rgba_unmultiplied(0, 0, 0, 150),
                        );
                        icons::paint_eq_bars(
                            ui.painter(),
                            thumb_rect.shrink(8.0),
                            time,
                            is_actively_playing,
                            self.ambient_color,
                        );
                    } else if row_resp.hovered() {
                        ui.painter().rect_filled(
                            thumb_rect,
                            6.0,
                            Color32::from_rgba_unmultiplied(0, 0, 0, 155),
                        );
                        icons::paint_play(ui.painter(), thumb_rect.center(), 14.0, Color32::WHITE);
                    }

                    // Right side: Heart + Duration
                    let heart_rect = Rect::from_center_size(
                        Pos2::new(row_rect.right() - 18.0, row_rect.center().y),
                        Vec2::splat(24.0),
                    );
                    let heart_resp = ui
                        .interact(
                            heart_rect,
                            ui.scope_id().with(("like", salt, idx)),
                            Sense::click(),
                        )
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text(if track.liked {
                            "Убрать из любимых"
                        } else {
                            "В любимые"
                        });
                    // Keep a faint heart always visible so the action is discoverable.
                    let h_color = if track.liked {
                        ACCENT_GOLD
                    } else if heart_resp.hovered() {
                        Color32::WHITE
                    } else {
                        TEXT_DIM.gamma_multiply(0.5)
                    };
                    icons::paint_heart(
                        ui.painter(),
                        heart_rect.center(),
                        if track.liked { 13.0 } else { 12.0 },
                        track.liked,
                        h_color,
                    );
                    if heart_resp.clicked() {
                        self.api.send(ApiCommand::ToggleLike {
                            track_id: track.id.clone(),
                            like: !track.liked,
                        });
                    }

                    let dur_str = format_ms(track.duration_ms);
                    let dur_x = heart_rect.left() - 8.0;
                    ui.painter().text(
                        Pos2::new(dur_x, row_rect.center().y),
                        egui::Align2::RIGHT_CENTER,
                        dur_str,
                        egui::FontId::monospace(11.0),
                        TEXT_DIM,
                    );

                    // Title & Artist
                    let text_left = thumb_rect.right() + 10.0;
                    let text_right = dur_x - 42.0;
                    let text_w = (text_right - text_left).max(40.0);
                    let text_clip = Rect::from_min_max(
                        Pos2::new(text_left, row_rect.top()),
                        Pos2::new(text_right, row_rect.bottom()),
                    );

                    let title_color = if is_current { ACCENT_GOLD } else { TEXT_PRIMARY };
                    let title_galley = ui.painter().layout(
                        track.title.clone(),
                        egui::FontId::proportional(13.0),
                        title_color,
                        text_w,
                    );
                    let artist_galley = ui.painter().layout(
                        track.artists.clone(),
                        egui::FontId::proportional(11.5),
                        TEXT_MUTED,
                        text_w,
                    );

                    let clipped = ui.painter().with_clip_rect(text_clip);
                    clipped.galley(
                        Pos2::new(text_left, row_rect.top() + 8.0),
                        title_galley,
                        title_color,
                    );
                    clipped.galley(
                        Pos2::new(text_left, row_rect.top() + 26.0),
                        artist_galley,
                        TEXT_MUTED,
                    );

                    if row_resp.clicked() && !heart_resp.clicked() {
                        if is_current {
                            self.toggle_play_pause();
                        } else {
                            self.start_queue(tracks.to_vec(), idx, is_wave);
                        }
                    }

                    ui.add_space(4.0);
                }
            });
    }

    fn render_player_dock(&mut self, ui: &mut egui::Ui) {
        let dock_rect = ui.max_rect();
        // Glowing ambient hairline at top of player dock
        ui.painter().line_segment(
            [
                Pos2::new(dock_rect.left() - 14.0, dock_rect.top() - 12.0),
                Pos2::new(dock_rect.right() + 14.0, dock_rect.top() - 12.0),
            ],
            Stroke::new(
                1.0,
                Color32::from_rgba_unmultiplied(
                    self.ambient_color.r(),
                    self.ambient_color.g(),
                    self.ambient_color.b(),
                    95,
                ),
            ),
        );

        let Some(track) = self.current_track.clone() else {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Выберите трек или включите волну")
                        .size(12.5)
                        .color(TEXT_MUTED),
                );
                if !self.wave_tracks.is_empty() {
                    ui.add_space(2.0);
                    keycap(ui, "Пробел");
                    ui.label(RichText::new("— запуск").size(10.5).color(TEXT_DIM));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if !self.wave_tracks.is_empty()
                        && ui
                            .add(
                                egui::Button::new(
                                    RichText::new("Моя волна")
                                        .size(12.0)
                                        .strong()
                                        .color(Color32::BLACK),
                                )
                                .fill(ACCENT_GOLD)
                                .stroke(Stroke::NONE)
                                .corner_radius(14.0),
                            )
                            .clicked()
                    {
                        self.start_queue(self.wave_tracks.clone(), 0, true);
                    }
                });
            });
            return;
        };

        // Top row: cover with ambient halo + metadata + heart
        ui.horizontal(|ui| {
            let (cov_rect, _) = ui.allocate_exact_size(Vec2::splat(52.0), Sense::hover());
            theme::paint_radial_glow(
                ui.painter(),
                cov_rect.center(),
                42.0,
                self.ambient_color,
                48,
            );

            if let Some(tex) = &self.current_cover {
                ui.painter().image(
                    tex.id(),
                    cov_rect,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
                ui.painter().rect_stroke(
                    cov_rect,
                    8.0,
                    Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 30)),
                    egui::StrokeKind::Inside,
                );
            } else {
                ui.painter().rect(
                    cov_rect,
                    8.0,
                    BG_CARD,
                    Stroke::new(1.0, BORDER_SUBTLE),
                    egui::StrokeKind::Inside,
                );
                icons::paint_music_note(ui.painter(), cov_rect.center(), 22.0, self.ambient_color);
            }

            ui.add_space(4.0);
            ui.vertical(|ui| {
                ui.set_max_width(ui.available_width() - 42.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(&track.title)
                            .size(14.0)
                            .strong()
                            .color(TEXT_PRIMARY),
                    )
                    .truncate(),
                );
                ui.add(
                    egui::Label::new(
                        RichText::new(&track.artists)
                            .size(12.0)
                            .color(TEXT_MUTED),
                    )
                    .truncate(),
                );
                if !self.current_quality_badge.is_empty() {
                    ui.add_space(2.0);
                    egui::Frame::new()
                        .fill(Color32::from_rgba_unmultiplied(
                            self.ambient_color.r(),
                            self.ambient_color.g(),
                            self.ambient_color.b(),
                            26,
                        ))
                        .corner_radius(4.0)
                        .inner_margin(egui::Margin::symmetric(5, 1))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(&self.current_quality_badge)
                                    .size(9.5)
                                    .strong()
                                    .color(self.ambient_color),
                            );
                        });
                }
            });

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (h_rect, h_resp) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
                let h_resp = h_resp
                    .on_hover_text(if track.liked {
                        "Убрать из любимых · L"
                    } else {
                        "В любимые · L"
                    })
                    .on_hover_cursor(CursorIcon::PointingHand);
                let h_color = if track.liked {
                    ACCENT_GOLD
                } else if h_resp.hovered() {
                    Color32::WHITE
                } else {
                    TEXT_MUTED
                };
                icons::paint_heart(ui.painter(), h_rect.center(), 16.0, track.liked, h_color);
                if h_resp.clicked() {
                    self.toggle_like_current(ui.ctx());
                }
            });
        });

        ui.add_space(8.0);

        // Sleek seek bar row
        let total_secs = (track.duration_ms as f32 / 1000.0).max(1.0);
        let live_secs = self.audio.pos().as_secs_f32().min(total_secs);
        let display_secs = self.seek_drag_secs.unwrap_or(live_secs);

        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format_secs(display_secs))
                    .size(10.5)
                    .monospace()
                    .color(TEXT_MUTED),
            );
            let bar_w = (ui.available_width() - 46.0).max(80.0);
            let seek_res = theme::sleek_seek_bar(
                ui,
                display_secs,
                total_secs,
                bar_w,
                ACCENT_GOLD_SOFT,
            );
            if seek_res.dragged {
                self.seek_drag_secs = Some(seek_res.value);
            }
            if seek_res.committed {
                self.seek_drag_secs = None;
                self.audio
                    .send(AudioCommand::Seek(Duration::from_secs_f32(seek_res.value)));
                self.sync_media_playback();
            }
            ui.label(
                RichText::new(format_secs(total_secs))
                    .size(10.5)
                    .monospace()
                    .color(TEXT_DIM),
            );
        });

        ui.add_space(6.0);

        // Transport controls + mini volume bar
        let time = ui.input(|i| i.time);
        ui.horizontal(|ui| {
            let (prev_rect, prev_resp) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
            let prev_resp = prev_resp
                .on_hover_text("Предыдущий трек · Ctrl + ←")
                .on_hover_cursor(CursorIcon::PointingHand);
            if prev_resp.hovered() {
                ui.painter().circle_filled(prev_rect.center(), 14.0, BG_CARD_HOVER);
            }
            icons::paint_prev(
                ui.painter(),
                prev_rect.center(),
                15.0,
                if prev_resp.hovered() {
                    Color32::WHITE
                } else {
                    TEXT_PRIMARY
                },
            );
            if prev_resp.clicked() {
                self.play_prev();
            }

            ui.add_space(2.0);
            let (pp_rect, pp_resp) = ui.allocate_exact_size(Vec2::splat(36.0), Sense::click());
            let pp_hover = pp_resp.hovered() || pp_resp.is_pointer_button_down_on();
            let pp_resp = pp_resp
                .on_hover_text(if self.loading_track_id.is_some() {
                    "Загружаю трек…"
                } else if self.audio.is_playing() && !self.audio.is_paused() {
                    "Пауза · Пробел"
                } else {
                    "Воспроизвести · Пробел"
                })
                .on_hover_cursor(CursorIcon::PointingHand);
            theme::paint_radial_glow(
                ui.painter(),
                pp_rect.center(),
                if pp_hover { 29.0 } else { 24.0 },
                ACCENT_GOLD,
                if pp_hover { 60 } else { 42 },
            );
            let pp_bg = if pp_hover {
                Color32::from_rgb(255, 218, 60)
            } else {
                ACCENT_GOLD
            };
            ui.painter()
                .circle_filled(pp_rect.center(), if pp_hover { 18.4 } else { 17.5 }, pp_bg);
            if self.loading_track_id.is_some() {
                icons::paint_spinner(ui.painter(), pp_rect.center(), 8.0, time, Color32::BLACK);
            } else if self.audio.is_playing() && !self.audio.is_paused() {
                icons::paint_pause(ui.painter(), pp_rect.center(), 15.0, Color32::BLACK);
            } else {
                icons::paint_play(
                    ui.painter(),
                    Pos2::new(pp_rect.center().x + 1.0, pp_rect.center().y),
                    15.0,
                    Color32::BLACK,
                );
            }
            if pp_resp.clicked() {
                self.toggle_play_pause();
            }

            ui.add_space(2.0);
            let (next_rect, next_resp) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
            let next_resp = next_resp
                .on_hover_text("Следующий трек · Ctrl + →")
                .on_hover_cursor(CursorIcon::PointingHand);
            if next_resp.hovered() {
                ui.painter().circle_filled(next_rect.center(), 14.0, BG_CARD_HOVER);
            }
            icons::paint_next(
                ui.painter(),
                next_rect.center(),
                15.0,
                if next_resp.hovered() {
                    Color32::WHITE
                } else {
                    TEXT_PRIMARY
                },
            );
            if next_resp.clicked() {
                self.play_next();
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::sleek_volume_bar(ui, &mut self.config.volume, 82.0) {
                    if self.config.volume > 0.01 {
                        self.volume_before_mute = self.config.volume;
                    }
                    self.audio.send(AudioCommand::SetVolume(self.config.volume));
                    self.config.save();
                }
                let vol_tip = if self.config.volume <= 0.01 {
                    "Включить звук · M".to_owned()
                } else {
                    format!(
                        "Громкость {}% · M — без звука",
                        (self.config.volume * 100.0).round() as i32
                    )
                };
                let (vol_rect, vol_resp) =
                    ui.allocate_exact_size(Vec2::splat(20.0), Sense::click());
                let vol_resp = vol_resp
                    .on_hover_text(vol_tip)
                    .on_hover_cursor(CursorIcon::PointingHand);
                icons::paint_volume(
                    ui.painter(),
                    vol_rect.center(),
                    15.0,
                    self.config.volume,
                    if vol_resp.hovered() {
                        Color32::WHITE
                    } else {
                        TEXT_MUTED
                    },
                );
                if vol_resp.clicked() {
                    self.toggle_mute(ui.ctx());
                }
            });
        });
    }
}

impl eframe::App for YmLiteApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.process_events(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        handle_borderless_resize(&ctx);
        self.handle_hotkeys(&ctx);

        // Smoothly interpolate ambient color towards current album accent
        if self.ambient_color != self.target_ambient_color {
            self.ambient_color = theme::lerp_color(self.ambient_color, self.target_ambient_color, 0.12);
            ctx.request_repaint_after(Duration::from_millis(33));
        }

        // Smooth 30fps updates ONLY when playing & window is visible (0% when paused or in tray)
        if self.loading_track_id.is_some() || (self.audio.is_playing() && !self.audio.is_paused())
        {
            ctx.request_repaint_after(Duration::from_millis(33));
        }

        match &self.auth {
            AuthState::Ready { display_name } => {
                let name = display_name.clone();
                self.render_main_ui(ui, name);
            }
            _ => {
                self.render_titlebar(ui, None);
                egui::CentralPanel::default()
                    .frame(egui::Frame::new().fill(BG_OBSIDIAN).inner_margin(14.0))
                    .show(ui, |ui| {
                        self.render_login(ui);
                    });
            }
        }

        self.render_toast(&ctx);

        // Crisp 1px obsidian window outline over everything
        let win_rect = ctx.content_rect();
        ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            ui.scope_id().with("win_border"),
        ))
        .rect_stroke(
            win_rect,
            0.0,
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 22)),
            egui::StrokeKind::Inside,
        );
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.audio.send(AudioCommand::Shutdown);
        self.config.save();
    }
}

fn handle_borderless_resize(ctx: &egui::Context) {
    let rect = ctx.content_rect();
    let Some(pos) = ctx.pointer_latest_pos() else {
        return;
    };
    let margin = 5.0;
    let left = pos.x <= rect.left() + margin;
    let right = pos.x >= rect.right() - margin;
    let top = pos.y <= rect.top() + margin;
    let bottom = pos.y >= rect.bottom() - margin;

    let dir = match (left, right, top, bottom) {
        (true, false, true, false) => Some(egui::ResizeDirection::NorthWest),
        (false, true, true, false) => Some(egui::ResizeDirection::NorthEast),
        (true, false, false, true) => Some(egui::ResizeDirection::SouthWest),
        (false, true, false, true) => Some(egui::ResizeDirection::SouthEast),
        (true, false, false, false) => Some(egui::ResizeDirection::West),
        (false, true, false, false) => Some(egui::ResizeDirection::East),
        (false, false, true, false) => Some(egui::ResizeDirection::North),
        (false, false, false, true) => Some(egui::ResizeDirection::South),
        _ => None,
    };

    if let Some(dir) = dir {
        let cursor = match dir {
            egui::ResizeDirection::North | egui::ResizeDirection::South => CursorIcon::ResizeVertical,
            egui::ResizeDirection::East | egui::ResizeDirection::West => CursorIcon::ResizeHorizontal,
            egui::ResizeDirection::NorthWest | egui::ResizeDirection::SouthEast => CursorIcon::ResizeNwSe,
            egui::ResizeDirection::NorthEast | egui::ResizeDirection::SouthWest => CursorIcon::ResizeNeSw,
        };
        ctx.set_cursor_icon(cursor);
        if ctx.input(|i| i.pointer.primary_pressed()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(dir));
        }
    }
}

fn render_empty_state(ui: &mut egui::Ui, title: &str, hint: &str) {
    ui.vertical_centered(|ui| {
        ui.add_space(34.0);
        let (badge, _) = ui.allocate_exact_size(Vec2::splat(48.0), Sense::hover());
        ui.painter().rect(
            badge,
            14.0,
            BG_CARD,
            Stroke::new(1.0, BORDER_SUBTLE),
            egui::StrokeKind::Inside,
        );
        icons::paint_music_note(ui.painter(), badge.center(), 22.0, TEXT_DIM);
        ui.add_space(10.0);
        ui.label(
            RichText::new(title)
                .size(13.0)
                .strong()
                .color(TEXT_MUTED),
        );
        ui.add_space(2.0);
        ui.label(RichText::new(hint).size(11.5).color(TEXT_DIM));
    });
}

fn hotkey_row(ui: &mut egui::Ui, keys: &[&str], label: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for key in keys {
            keycap(ui, key);
        }
    });
    ui.label(RichText::new(label).size(11.5).color(TEXT_MUTED));
    ui.end_row();
}

fn keycap(ui: &mut egui::Ui, text: &str) {
    egui::Frame::new()
        .fill(BG_SURFACE)
        .stroke(Stroke::new(1.0, BORDER_SUBTLE))
        .corner_radius(5.0)
        .inner_margin(egui::Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.label(
                RichText::new(text)
                    .size(10.5)
                    .monospace()
                    .color(TEXT_PRIMARY),
            );
        });
}

fn volume_label(volume: f32) -> String {
    if volume <= 0.01 {
        "Без звука".to_owned()
    } else {
        format!("Громкость {}%", (volume * 100.0).round() as i32)
    }
}

fn update_like_in_vec(list: &mut [TrackItem], track_id: &str, liked: bool) {
    for item in list {
        if item.id == track_id {
            item.liked = liked;
        }
    }
}

fn decode_cover_with_accent(
    ctx: &egui::Context,
    bytes: &[u8],
) -> Option<(egui::TextureHandle, Color32)> {
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    let accent = theme::extract_accent_color(img.as_raw());
    let size = [img.width() as usize, img.height() as usize];
    let color_image = egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw());
    let tex = ctx.load_texture("track_cover", color_image, egui::TextureOptions::LINEAR);
    Some((tex, accent))
}

fn format_ms(ms: u64) -> String {
    let total = ms / 1000;
    format!("{:02}:{:02}", total / 60, total % 60)
}

fn format_secs(secs: f32) -> String {
    let total = secs.max(0.0) as u64;
    format!("{:02}:{:02}", total / 60, total % 60)
}
