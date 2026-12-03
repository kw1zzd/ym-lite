//! Asynchronous Yandex Music API worker backed by `yamu` and a lightweight Tokio runtime.

use std::{
    collections::HashSet,
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::Duration,
};

use eframe::egui;
use tokio::sync::mpsc as tokio_mpsc;
use yamu::{
    Client,
    auth::{DeviceAuth, DeviceTokenPoll},
    credentials::{CredentialStore, Credentials, DEFAULT_PROFILE, RefreshPolicy},
    models::{AudioCodec, DownloadOptions, DownloadQuality, Id, Playlist, StationId, Track},
};

use crate::config::QualityPreset;

#[derive(Clone, Debug)]
pub struct TrackItem {
    pub id: String,
    pub album_id: Option<String>,
    pub title: String,
    pub artists: String,
    pub album: String,
    pub duration_ms: u64,
    pub cover_url: Option<String>,
    pub liked: bool,
}

impl TrackItem {
    pub fn from_api(track: &Track, liked_ids: &HashSet<String>) -> Self {
        let id = track.id.to_string();
        let title = track
            .title
            .clone()
            .unwrap_or_else(|| "Без названия".to_owned());
        let artists = if track.artists.is_empty() {
            "Неизвестный исполнитель".to_owned()
        } else {
            track
                .artists
                .iter()
                .filter_map(|a| a.name.as_deref())
                .collect::<Vec<_>>()
                .join(", ")
        };
        let album = track
            .albums
            .first()
            .and_then(|a| a.title.clone())
            .unwrap_or_default();
        let album_id = track
            .albums
            .first()
            .and_then(|a| a.id.as_ref().map(ToString::to_string));
        let cover_url = track.cover_url("200x200");
        let liked = liked_ids.contains(&id);

        Self {
            id,
            album_id,
            title,
            artists,
            album,
            duration_ms: track.duration_ms.unwrap_or(0),
            cover_url,
            liked,
        }
    }

    pub fn api_track_id(&self) -> String {
        match &self.album_id {
            Some(album_id) => format!("{}:{album_id}", self.id),
            None => self.id.clone(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct PlaylistSummary {
    pub owner: String,
    pub kind: String,
    pub title: String,
    pub track_count: u64,
}

#[derive(Clone, Debug)]
pub struct StationSummary {
    pub kind: String,
    pub tag: String,
    pub name: String,
}

#[derive(Debug)]
pub enum ApiCommand {
    RestoreSession,
    StartDeviceAuth,
    CancelAuth,
    LoginWithToken(String),
    Logout,
    LoadWave {
        station_kind: String,
        station_tag: String,
        queue_tail: Option<String>,
        append: bool,
    },
    LoadLikedTracks,
    LoadPlaylists,
    LoadPlaylistTracks {
        owner: String,
        kind: String,
        title: String,
    },
    Search(String),
    ToggleLike {
        track_id: String,
        like: bool,
    },
    FetchTrackAudio {
        track: TrackItem,
        quality: QualityPreset,
    },
    FetchCover(String),
}

#[derive(Debug)]
pub enum ApiEvent {
    SessionRestored {
        display_name: String,
    },
    LoggedOut,
    AuthCode {
        user_code: String,
        verification_url: String,
    },
    AuthFailed(String),
    StationsLoaded(Vec<StationSummary>),
    WaveLoaded {
        tracks: Vec<TrackItem>,
        append: bool,
    },
    LikedLoaded(Vec<TrackItem>),
    PlaylistsLoaded(Vec<PlaylistSummary>),
    PlaylistTracksLoaded {
        title: String,
        tracks: Vec<TrackItem>,
    },
    SearchLoaded(Vec<TrackItem>),
    LikeUpdated {
        track_id: String,
        liked: bool,
    },
    TrackAudioReady {
        track: TrackItem,
        bytes: Vec<u8>,
        decryption_key: Option<String>,
        hint: String,
        quality_badge: String,
        cover_bytes: Option<Vec<u8>>,
    },
    TrackAudioFailed {
        track_id: String,
        was_lossless: bool,
        message: String,
    },
    CoverLoaded {
        url: String,
        bytes: Vec<u8>,
    },
    Error(String),
}

pub struct YandexHandle {
    tx: tokio_mpsc::UnboundedSender<ApiCommand>,
    pub rx: Receiver<ApiEvent>,
}

impl YandexHandle {
    pub fn spawn(egui_ctx: egui::Context) -> Self {
        let (cmd_tx, mut cmd_rx) = tokio_mpsc::unbounded_channel::<ApiCommand>();
        let (evt_tx, evt_rx) = mpsc::channel::<ApiEvent>();

        thread::Builder::new()
            .name("ym-api".to_owned())
            .spawn(move || {
                let rt = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                    .expect("failed to build tokio runtime");

                rt.block_on(async move {
                    let mut state = WorkerState::new(evt_tx, egui_ctx);
                    while let Some(cmd) = cmd_rx.recv().await {
                        state.handle(cmd).await;
                    }
                });
            })
            .expect("failed to spawn api thread");

        Self { tx: cmd_tx, rx: evt_rx }
    }

    pub fn send(&self, cmd: ApiCommand) {
        let _ = self.tx.send(cmd);
    }
}

struct WorkerState {
    client: Option<Client>,
    user_id: Option<Id>,
    liked_ids: HashSet<String>,
    http_cover: reqwest::Client,
    auth_cancel: Option<tokio::sync::watch::Sender<bool>>,
    evt_tx: Sender<ApiEvent>,
    egui_ctx: egui::Context,
}

impl WorkerState {
    fn new(evt_tx: Sender<ApiEvent>, egui_ctx: egui::Context) -> Self {
        let http_cover = reqwest::Client::builder()
            .timeout(Duration::from_secs(8))
            .build()
            .unwrap_or_default();

        Self {
            client: None,
            user_id: None,
            liked_ids: HashSet::new(),
            http_cover,
            auth_cancel: None,
            evt_tx,
            egui_ctx,
        }
    }

    fn emit(&self, event: ApiEvent) {
        let _ = self.evt_tx.send(event);
        self.egui_ctx.request_repaint();
    }

    async fn handle(&mut self, cmd: ApiCommand) {
        match cmd {
            ApiCommand::RestoreSession => self.restore_session().await,
            ApiCommand::StartDeviceAuth => self.start_device_auth().await,
            ApiCommand::CancelAuth => {
                if let Some(cancel) = self.auth_cancel.take() {
                    let _ = cancel.send(true);
                }
            }
            ApiCommand::LoginWithToken(token) => self.login_with_token(token, true).await,
            ApiCommand::Logout => {
                if let Some(cancel) = self.auth_cancel.take() {
                    let _ = cancel.send(true);
                }
                self.client = None;
                self.user_id = None;
                self.liked_ids.clear();
                if let Ok(store) = CredentialStore::open_default() {
                    let _ = store.delete(DEFAULT_PROFILE);
                }
                self.emit(ApiEvent::LoggedOut);
            }
            ApiCommand::LoadWave {
                station_kind,
                station_tag,
                queue_tail,
                append,
            } => {
                self.load_wave(station_kind, station_tag, queue_tail, append)
                    .await;
            }
            ApiCommand::LoadLikedTracks => self.load_liked_tracks().await,
            ApiCommand::LoadPlaylists => self.load_playlists().await,
            ApiCommand::LoadPlaylistTracks { owner, kind, title } => {
                self.load_playlist_tracks(owner, kind, title).await;
            }
            ApiCommand::Search(query) => self.search(query).await,
            ApiCommand::ToggleLike { track_id, like } => self.toggle_like(track_id, like).await,
            ApiCommand::FetchTrackAudio { track, quality } => {
                self.fetch_track_audio(track, quality).await;
            }
            ApiCommand::FetchCover(url) => {
                self.fetch_cover(url).await;
            }
        }
    }

    async fn restore_session(&mut self) {
        let Ok(store) = CredentialStore::open_default() else {
            self.emit(ApiEvent::LoggedOut);
            return;
        };
        let Ok(auth) = DeviceAuth::new() else {
            self.emit(ApiEvent::LoggedOut);
            return;
        };
        match store
            .resolve(DEFAULT_PROFILE, &auth, RefreshPolicy::default())
            .await
        {
            Ok(resolved) => {
                let token = resolved.credentials.access_token().to_owned();
                self.login_with_token(token, false).await;
            }
            Err(_) => {
                self.emit(ApiEvent::LoggedOut);
            }
        }
    }

    async fn start_device_auth(&mut self) {
        if let Some(cancel) = self.auth_cancel.take() {
            let _ = cancel.send(true);
        }

        let auth = match DeviceAuth::new() {
            Ok(auth) => auth,
            Err(err) => {
                self.emit(ApiEvent::AuthFailed(format!(
                    "Не удалось инициализировать OAuth: {err}"
                )));
                return;
            }
        };

        let code = match auth.request_device_code().await {
            Ok(code) => code,
            Err(err) => {
                self.emit(ApiEvent::AuthFailed(format!(
                    "Не удалось запросить код входа: {err}"
                )));
                return;
            }
        };

        self.emit(ApiEvent::AuthCode {
            user_code: code.user_code.clone(),
            verification_url: code.verification_url.clone(),
        });

        let (cancel_tx, mut cancel_rx) = tokio::sync::watch::channel(false);
        self.auth_cancel = Some(cancel_tx);

        let evt_tx = self.evt_tx.clone();
        let ctx = self.egui_ctx.clone();
        let mut interval = Duration::from_secs(code.interval.max(2));
        let deadline = tokio::time::Instant::now() + Duration::from_secs(code.expires_in);
        let device_code = code.device_code;

        loop {
            if tokio::time::Instant::now() >= deadline {
                let _ = evt_tx.send(ApiEvent::AuthFailed(
                    "Время действия кода истекло, попробуйте снова".to_owned(),
                ));
                ctx.request_repaint();
                return;
            }

            tokio::select! {
                _ = cancel_rx.changed() => {
                    if *cancel_rx.borrow() {
                        return;
                    }
                }
                _ = tokio::time::sleep(interval) => {}
            }

            match auth.poll_device_token_event(&device_code).await {
                Ok(DeviceTokenPoll::Authorized(token)) => {
                    if let Ok(store) = CredentialStore::open_default()
                        && let Ok(creds) = Credentials::from_oauth_token(&token)
                    {
                        let _ = store.save(DEFAULT_PROFILE, &creds);
                    }
                    self.auth_cancel = None;
                    self.login_with_token(token.access_token().to_owned(), false)
                        .await;
                    return;
                }
                Ok(DeviceTokenPoll::Pending) => {}
                Ok(DeviceTokenPoll::SlowDown) => {
                    interval += Duration::from_secs(3);
                }
                Err(err) => {
                    self.auth_cancel = None;
                    let _ = evt_tx.send(ApiEvent::AuthFailed(format!(
                        "Ошибка подтверждения входа: {err}"
                    )));
                    ctx.request_repaint();
                    return;
                }
            }
        }
    }

    async fn login_with_token(&mut self, token: String, persist: bool) {
        let token = token.trim().to_owned();
        if token.is_empty() {
            self.emit(ApiEvent::AuthFailed("Пустой токен".to_owned()));
            return;
        }

        let client = match Client::new(token.clone()) {
            Ok(client) => client,
            Err(err) => {
                self.emit(ApiEvent::AuthFailed(format!(
                    "Ошибка создания клиента: {err}"
                )));
                return;
            }
        };

        let status = match client.account_status().await {
            Ok(status) => status,
            Err(err) => {
                self.emit(ApiEvent::AuthFailed(format!(
                    "Токен не подошёл или нет сети: {err}"
                )));
                return;
            }
        };

        let Some(account) = status.account else {
            self.emit(ApiEvent::AuthFailed(
                "Аккаунт не найден в ответе API".to_owned(),
            ));
            return;
        };

        let Some(uid) = account.uid.clone() else {
            self.emit(ApiEvent::AuthFailed(
                "В профиле отсутствует user_id (требуется авторизация)".to_owned(),
            ));
            return;
        };

        if persist
            && let Ok(store) = CredentialStore::open_default()
            && let Ok(creds) = Credentials::from_access_token(token)
        {
            let _ = store.save(DEFAULT_PROFILE, &creds);
        }

        let display_name = account
            .display_name
            .or(account.full_name)
            .or(account.login)
            .unwrap_or_else(|| format!("ID {uid}"));

        // Preload liked IDs so heart icons render accurately.
        if let Ok(Some(list)) = client.liked_tracks(uid.clone(), 0).await {
            self.liked_ids = list.tracks.iter().map(|t| t.id.to_string()).collect();
        }

        self.user_id = Some(uid);
        self.client = Some(client);

        self.emit(ApiEvent::SessionRestored { display_name });

        // Immediately populate default wave & stations.
        self.load_stations().await;
        self.load_wave("user".to_owned(), "onyourwave".to_owned(), None, false)
            .await;
    }

    async fn load_stations(&self) {
        let Some(client) = &self.client else {
            return;
        };
        let Ok(dashboard) = client.stations_dashboard().await else {
            return;
        };
        let mut stations = Vec::new();
        for res in dashboard.stations {
            if let Some(st) = res.station
                && let Some(id) = st.id
            {
                let name = st
                    .name
                    .or(res.rup_title)
                    .or(res.custom_name)
                    .unwrap_or_else(|| format!("{}:{}", id.kind, id.tag));
                stations.push(StationSummary {
                    kind: id.kind,
                    tag: id.tag,
                    name,
                });
            }
        }
        self.emit(ApiEvent::StationsLoaded(stations));
    }

    async fn load_wave(
        &self,
        station_kind: String,
        station_tag: String,
        queue_tail: Option<String>,
        append: bool,
    ) {
        let Some(client) = &self.client else {
            return;
        };
        let station = StationId {
            kind: station_kind,
            tag: station_tag,
        };
        let queue = queue_tail.map(Id::from);
        match client.station_tracks(&station, queue).await {
            Ok(data) => {
                let tracks: Vec<TrackItem> = data
                    .sequence
                    .into_iter()
                    .filter_map(|seq| {
                        let liked_override = seq.liked;
                        let mut item = TrackItem::from_api(&seq.track?, &self.liked_ids);
                        if let Some(liked) = liked_override {
                            item.liked = liked;
                        }
                        Some(item)
                    })
                    .collect();
                self.emit(ApiEvent::WaveLoaded { tracks, append });
            }
            Err(err) => {
                self.emit(ApiEvent::Error(format!(
                    "Не удалось загрузить волну: {err}"
                )));
            }
        }
    }

    async fn load_liked_tracks(&mut self) {
        let (Some(client), Some(uid)) = (&self.client, &self.user_id) else {
            return;
        };
        match client.liked_tracks(uid.clone(), 0).await {
            Ok(Some(list)) => {
                self.liked_ids = list.tracks.iter().map(|t| t.id.to_string()).collect();
                match client.tracks_from_list(&list).await {
                    Ok(tracks) => {
                        let items = tracks
                            .iter()
                            .map(|t| TrackItem::from_api(t, &self.liked_ids))
                            .collect();
                        self.emit(ApiEvent::LikedLoaded(items));
                    }
                    Err(err) => self.emit(ApiEvent::Error(format!(
                        "Ошибка загрузки любимых треков: {err}"
                    ))),
                }
            }
            Ok(None) => self.emit(ApiEvent::LikedLoaded(Vec::new())),
            Err(err) => self.emit(ApiEvent::Error(format!(
                "Ошибка списка лайков: {err}"
            ))),
        }
    }

    async fn load_playlists(&self) {
        let (Some(client), Some(uid)) = (&self.client, &self.user_id) else {
            return;
        };
        match client.user_playlists(uid.clone()).await {
            Ok(playlists) => {
                let summaries = playlists
                    .into_iter()
                    .filter_map(|p| playlist_summary(&p))
                    .collect();
                self.emit(ApiEvent::PlaylistsLoaded(summaries));
            }
            Err(err) => self.emit(ApiEvent::Error(format!(
                "Ошибка загрузки плейлистов: {err}"
            ))),
        }
    }

    async fn load_playlist_tracks(&self, owner: String, kind: String, title: String) {
        let Some(client) = &self.client else {
            return;
        };
        match client.playlist(owner, kind).await {
            Ok(playlist) => {
                let mut missing_ids = Vec::new();
                let mut direct_tracks = Vec::new();
                for entry in &playlist.tracks {
                    if let Some(track) = &entry.track {
                        direct_tracks.push(TrackItem::from_api(track, &self.liked_ids));
                    } else {
                        missing_ids.push(entry.track_id());
                    }
                }
                if !missing_ids.is_empty() {
                    for chunk in missing_ids.chunks(100) {
                        if let Ok(expanded) = client.tracks(chunk.iter().map(String::as_str)).await
                        {
                            for t in &expanded {
                                direct_tracks.push(TrackItem::from_api(t, &self.liked_ids));
                            }
                        }
                    }
                }
                self.emit(ApiEvent::PlaylistTracksLoaded {
                    title,
                    tracks: direct_tracks,
                });
            }
            Err(err) => self.emit(ApiEvent::Error(format!(
                "Ошибка открытия плейлиста: {err}"
            ))),
        }
    }

    async fn search(&self, query: String) {
        let Some(client) = &self.client else {
            return;
        };
        let query = query.trim();
        if query.is_empty() {
            return;
        }
        match client.search(query).await {
            Ok(res) => {
                let items = res
                    .tracks
                    .map(|page| {
                        page.results
                            .iter()
                            .map(|t| TrackItem::from_api(t, &self.liked_ids))
                            .collect()
                    })
                    .unwrap_or_default();
                self.emit(ApiEvent::SearchLoaded(items));
            }
            Err(err) => self.emit(ApiEvent::Error(format!("Ошибка поиска: {err}"))),
        }
    }

    async fn toggle_like(&mut self, track_id: String, like: bool) {
        let (Some(client), Some(uid)) = (&self.client, &self.user_id) else {
            return;
        };
        let res = if like {
            client.like_tracks(uid.clone(), [track_id.as_str()]).await
        } else {
            client.unlike_tracks(uid.clone(), [track_id.as_str()]).await
        };
        match res {
            Ok(_) => {
                if like {
                    self.liked_ids.insert(track_id.clone());
                } else {
                    self.liked_ids.remove(&track_id);
                }
                self.emit(ApiEvent::LikeUpdated {
                    track_id,
                    liked: like,
                });
            }
            Err(err) => self.emit(ApiEvent::Error(format!("Не удалось обновить лайк: {err}"))),
        }
    }

    async fn fetch_track_audio(&self, track: TrackItem, quality: QualityPreset) {
        let (Some(client), Some(uid)) = (&self.client, &self.user_id) else {
            return;
        };

        let options = match quality {
            QualityPreset::Balanced => DownloadOptions {
                quality: DownloadQuality::Normal,
                codecs: vec![
                    AudioCodec::Mp3,
                    AudioCodec::AacMp4,
                    AudioCodec::Aac,
                    AudioCodec::HeAacMp4,
                    AudioCodec::HeAac,
                ],
            },
            QualityPreset::Lossless => DownloadOptions {
                quality: DownloadQuality::Lossless,
                codecs: vec![
                    AudioCodec::Flac,
                    AudioCodec::FlacMp4,
                    AudioCodec::Mp3,
                    AudioCodec::AacMp4,
                    AudioCodec::Aac,
                ],
            },
        };

        let info = match client
            .download_info(uid.clone(), track.id.as_str(), &options)
            .await
        {
            Ok(info) => info,
            Err(err) => {
                self.emit(ApiEvent::TrackAudioFailed {
                    track_id: track.id,
                    was_lossless: quality == QualityPreset::Lossless,
                    message: format!("Не удалось получить поток: {err}"),
                });
                return;
            }
        };

        let mut downloaded_bytes = None;
        let mut last_err = String::new();
        for url in &info.urls {
            match client.open_audio_stream(url).await {
                Ok(resp) => match resp.bytes().await {
                    Ok(bytes) => {
                        downloaded_bytes = Some(bytes.to_vec());
                        break;
                    }
                    Err(err) => last_err = err.to_string(),
                },
                Err(err) => last_err = err.to_string(),
            }
        }

        let Some(bytes) = downloaded_bytes else {
            self.emit(ApiEvent::TrackAudioFailed {
                track_id: track.id,
                was_lossless: quality == QualityPreset::Lossless,
                message: format!("CDN не отдал аудио: {last_err}"),
            });
            return;
        };

        let cover_bytes = if let Some(url) = &track.cover_url {
            match self.http_cover.get(url).send().await {
                Ok(resp) if resp.status().is_success() => {
                    resp.bytes().await.ok().map(|b| b.to_vec())
                }
                _ => None,
            }
        } else {
            None
        };

        let hint = info.codec.file_extension().to_owned();
        let quality_badge = format!("{} {}k", info.codec.as_str().to_uppercase(), info.bitrate);

        self.emit(ApiEvent::TrackAudioReady {
            track,
            bytes,
            decryption_key: info.decryption_key,
            hint,
            quality_badge,
            cover_bytes,
        });
    }

    async fn fetch_cover(&self, url: String) {
        if let Ok(resp) = self.http_cover.get(&url).send().await
            && resp.status().is_success()
            && let Ok(bytes) = resp.bytes().await
        {
            self.emit(ApiEvent::CoverLoaded {
                url,
                bytes: bytes.to_vec(),
            });
        }
    }
}

fn playlist_summary(p: &Playlist) -> Option<PlaylistSummary> {
    let pid = p.playlist_id()?;
    Some(PlaylistSummary {
        owner: pid.owner.to_string(),
        kind: pid.kind.to_string(),
        title: p
            .title
            .clone()
            .unwrap_or_else(|| "Без названия".to_owned()),
        track_count: p.track_count.unwrap_or(p.tracks.len() as u64),
    })
}
