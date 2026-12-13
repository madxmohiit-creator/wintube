#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod downloads;
mod innertube;
mod player;
mod storage;

use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use anyhow::Result;
use parking_lot::Mutex;
use slint::{ComponentHandle, Image, ModelRc, SharedString, VecModel, Weak};
use tokio::runtime::Runtime;

use crate::config::theme::ThemeSettings;
use crate::downloads::manager::DownloadManager;
use crate::innertube::client::{DecodedImage, InnerTubeClient};
use crate::innertube::models::{ChannelProfile, PlayerManifest, VideoComment, VideoMetadata};
use crate::innertube::parser::format_compact_count;
use crate::player::{PlayerCommand, VideoEngine};
use crate::storage::db::Database;

slint::include_modules!();

#[derive(Clone)]
struct AppState {
    rt: Arc<Runtime>,
    db: Arc<Database>,
    client: Arc<InnerTubeClient>,
    engine: VideoEngine,
    downloads: Arc<DownloadManager>,
    video_cache: Arc<Mutex<HashMap<String, VideoMetadata>>>,
    manifest_cache: Arc<Mutex<HashMap<String, PlayerManifest>>>,
    vote_totals: Arc<Mutex<(u64, u64)>>,
    active_video_url: Arc<Mutex<Option<String>>>,
    active_audio_idx: Arc<Mutex<usize>>,
    ui: Weak<AppWindow>,
    pip: Weak<PipWindow>,
    pip_open: Arc<AtomicBool>,
}

fn main() -> Result<()> {
    let rt = Arc::new(
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()?,
    );

    let db = Arc::new(Database::open_default()?);
    let theme_settings = ThemeSettings::load(&db).unwrap_or_default();
    let client = Arc::new(InnerTubeClient::new()?);

    let ui = AppWindow::new()?;
    let pip = PipWindow::new()?;

    ui.global::<Theme>().set_preset_index(theme_settings.preset_index);
    ui.global::<Theme>()
        .set_vibrancy_mode(SharedString::from(theme_settings.vibrancy_mode.as_str()));
    ui.set_ambient_mode(theme_settings.ambient_mode);
    ui.set_watched_count(db.watch_history_count().unwrap_or(0) as i32);

    ui.show()?;
    apply_windows_glass(&ui, &theme_settings.vibrancy_mode);

    let ui_weak = ui.as_weak();
    let pip_weak = pip.as_weak();
    let pip_open = Arc::new(AtomicBool::new(false));

    let engine = VideoEngine::spawn(
        rt.clone(),
        client.clone(),
        ui_weak.clone(),
        pip_weak.clone(),
        pip_open.clone(),
    );
    let downloads = Arc::new(DownloadManager::new(
        rt.clone(),
        db.clone(),
        client.clone(),
        ui_weak.clone(),
    ));

    let state = AppState {
        rt,
        db,
        client,
        engine,
        downloads,
        video_cache: Arc::new(Mutex::new(HashMap::new())),
        manifest_cache: Arc::new(Mutex::new(HashMap::new())),
        vote_totals: Arc::new(Mutex::new((0, 0))),
        active_video_url: Arc::new(Mutex::new(None)),
        active_audio_idx: Arc::new(Mutex::new(0)),
        ui: ui_weak,
        pip: pip_weak,
        pip_open,
    };

    refresh_playlists_ui(&ui, &state.db);
    refresh_downloads_ui(&ui, &state.db);
    spawn_topic_feed(state.clone(), 0);

    bind_navigation_and_search(&ui, &state);
    bind_player_and_pip(&ui, &pip, &state);
    bind_library_and_settings(&ui, &state);

    ui.run()?;
    Ok(())
}

fn bind_navigation_and_search(ui: &AppWindow, state: &AppState) {
    let s = state.clone();
    ui.on_refresh_home(move || {
        let topic = s
            .ui
            .upgrade()
            .map(|app| {
                app.set_is_loading(true);
                app.get_active_topic()
            })
            .unwrap_or(0);
        spawn_topic_feed(s.clone(), topic);
    });

    let s = state.clone();
    ui.on_select_topic(move |topic_idx| {
        if let Some(app) = s.ui.upgrade() {
            app.set_is_loading(true);
        }
        spawn_topic_feed(s.clone(), topic_idx);
    });

    let s = state.clone();
    ui.on_search_requested(move |query| {
        let filter = s.ui.upgrade().map(|a| a.get_search_filter()).unwrap_or(0);
        spawn_search(s.clone(), query.to_string(), filter);
    });

    let s = state.clone();
    ui.on_search_filter_changed(move |filter_idx| {
        let query = s
            .ui
            .upgrade()
            .map(|a| a.get_search_query().to_string())
            .unwrap_or_default();
        spawn_search(s.clone(), query, filter_idx);
    });

    let s = state.clone();
    ui.on_open_channel(move |channel_name| {
        let name = channel_name.to_string();
        if name.trim().is_empty() {
            return;
        }
        if let Some(app) = s.ui.upgrade() {
            app.set_player_open(false);
            app.set_channel_open(true);
            app.set_channel_loading(true);
            app.set_active_channel(ChannelProfileData {
                id: SharedString::default(),
                name: SharedString::from(name.as_str()),
                handle: SharedString::default(),
                subscribers: SharedString::default(),
                description: SharedString::default(),
                avatar: Image::default(),
                banner: Image::default(),
            });
            app.set_channel_videos(ModelRc::from(Rc::new(VecModel::from(Vec::new()))));
        }

        let sc = s.clone();
        s.rt.spawn(async move {
            if let Ok((profile, videos)) = sc.client.fetch_channel(&name).await {
                {
                    let mut map = sc.video_cache.lock();
                    for v in &videos {
                        map.insert(v.id.clone(), v.clone());
                    }
                }
                let (avatar_buf, banner_buf, thumbs) = tokio::join!(
                    sc.client.fetch_image(&profile.avatar_url),
                    sc.client.fetch_image(&profile.banner_url),
                    sc.client.fetch_thumbnails_parallel(&videos),
                );
                let pairs: Vec<(VideoMetadata, DecodedImage)> =
                    videos.into_iter().zip(thumbs.into_iter()).collect();
                let ui_c = sc.ui.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(app) = ui_c.upgrade() {
                        app.set_active_channel(ChannelProfileData {
                            id: SharedString::from(profile.id.as_str()),
                            name: SharedString::from(profile.name.as_str()),
                            handle: SharedString::from(profile.handle.as_str()),
                            subscribers: SharedString::from(profile.subscribers.as_str()),
                            description: SharedString::from(profile.description.as_str()),
                            avatar: buf_to_image(avatar_buf),
                            banner: buf_to_image(banner_buf),
                        });
                        let model: Vec<VideoCardData> = pairs
                            .into_iter()
                            .map(|(v, b)| to_video_card(&v, buf_to_image(b), false))
                            .collect();
                        app.set_channel_videos(ModelRc::from(Rc::new(VecModel::from(model))));
                        app.set_channel_loading(false);
                    }
                });
            } else {
                let ui_c = sc.ui.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(app) = ui_c.upgrade() {
                        app.set_channel_loading(false);
                    }
                });
            }
        });
    });
}

fn bind_player_and_pip(ui: &AppWindow, pip: &PipWindow, state: &AppState) {
    let s = state.clone();
    ui.on_play_video(move |video_id| start_video_playback(s.clone(), video_id.to_string()));

    let s = state.clone();
    ui.on_close_player(move || {
        s.engine.send(PlayerCommand::Stop);
        if let Some(app) = s.ui.upgrade() {
            app.set_player_open(false);
            app.set_is_playing(false);
            app.set_dock_folded(false);
            app.set_player_status(SharedString::default());
        }
    });

    let s = state.clone();
    ui.on_toggle_play_pause(move || s.engine.send(PlayerCommand::TogglePause));

    let s = state.clone();
    ui.on_toggle_mute(move || {
        if let Some(app) = s.ui.upgrade() {
            let next = !app.get_is_muted();
            app.set_is_muted(next);
            s.engine.send(PlayerCommand::SetMuted(next));
        }
    });

    let s = state.clone();
    ui.on_toggle_audio_only(move || {
        if let Some(app) = s.ui.upgrade() {
            let next = !app.get_audio_only();
            app.set_audio_only(next);
            s.engine.send(PlayerCommand::SetAudioOnly(next));
        }
    });

    let s = state.clone();
    ui.on_seek_relative(move |delta| s.engine.send(PlayerCommand::SeekDeltaSecs(delta as f64)));

    let s = state.clone();
    ui.on_seek_ratio(move |ratio| s.engine.send(PlayerCommand::SeekPercent(ratio)));

    let s = state.clone();
    ui.on_toggle_like(move || apply_vote(&s, 1));

    let s = state.clone();
    ui.on_toggle_dislike(move || apply_vote(&s, -1));

    let s = state.clone();
    ui.on_select_quality(move |itag| {
        let Some(app) = s.ui.upgrade() else { return };
        let vid = app.get_current_video().id.to_string();
        let manifest_opt = s.manifest_cache.lock().get(&vid).cloned();
        let Some(manifest) = manifest_opt else { return };
        let Some(fmt) = manifest.formats.iter().find(|f| f.itag == itag as u32) else { return };
        let Some(url) = fmt.url.clone() else { return };

        app.set_selected_quality(SharedString::from(fmt.quality_label.as_str()));
        app.set_selected_itag(itag);
        *s.active_video_url.lock() = Some(url.clone());

        let aud_idx = *s.active_audio_idx.lock();
        let (audio_url, audio_len) = if fmt.is_progressive && aud_idx == 0 {
            (None, None)
        } else {
            let tr = manifest
                .audio_tracks
                .get(aud_idx)
                .or_else(|| manifest.audio_tracks.first());
            (tr.map(|t| t.url.clone()), tr.and_then(|t| t.content_length))
        };

        s.engine.send(PlayerCommand::PlayStream {
            video_id: vid,
            video_url: Some(url),
            video_content_length: fmt.content_length,
            video_itag: fmt.itag,
            video_height: fmt.height.unwrap_or(720),
            audio_url,
            audio_content_length: audio_len,
            user_agent: manifest.user_agent,
            client_used: manifest.client_used,
            audio_only: app.get_audio_only(),
        });
    });

    let s = state.clone();
    ui.on_select_audio_track(move |idx| {
        let Some(app) = s.ui.upgrade() else { return };
        let vid = app.get_current_video().id.to_string();
        let manifest_opt = s.manifest_cache.lock().get(&vid).cloned();
        let Some(manifest) = manifest_opt else { return };
        let i = idx.max(0) as usize;
        let Some(track) = manifest.audio_tracks.get(i) else { return };

        *s.active_audio_idx.lock() = i;
        app.set_selected_audio_label(SharedString::from(track.label.as_str()));

        let cur_vid = s.active_video_url.lock().clone().or_else(|| {
            manifest
                .formats
                .iter()
                .find(|f| f.url.is_some() && f.mime_type.contains("video/mp4"))
                .and_then(|f| f.url.clone())
        });

        s.engine.send(PlayerCommand::PlayStream {
            video_id: vid,
            video_url: cur_vid,
            video_content_length: None,
            video_itag: app.get_selected_itag().max(0) as u32,
            video_height: 720,
            audio_url: Some(track.url.clone()),
            audio_content_length: track.content_length,
            user_agent: manifest.user_agent,
            client_used: manifest.client_used,
            audio_only: app.get_audio_only(),
        });
    });

    // Always-on-top Picture-in-Picture window
    let s = state.clone();
    ui.on_open_pip(move || {
        if let (Some(app), Some(pip_win)) = (s.ui.upgrade(), s.pip.upgrade()) {
            pip_win.set_video_frame(app.get_video_frame());
            pip_win.set_video_title(app.get_current_video().title);
            pip_win.set_is_playing(app.get_is_playing());
            app.set_player_open(false);
            app.set_dock_folded(false);
            s.pip_open.store(true, Ordering::Relaxed);
            let _ = pip_win.show();
        }
    });

    let s = state.clone();
    pip.on_toggle_play(move || s.engine.send(PlayerCommand::TogglePause));

    let s = state.clone();
    pip.on_restore_main(move || {
        if let (Some(app), Some(pip_win)) = (s.ui.upgrade(), s.pip.upgrade()) {
            s.pip_open.store(false, Ordering::Relaxed);
            let _ = pip_win.hide();
            app.set_dock_folded(true);
            app.set_player_open(true);
        }
    });

    let s = state.clone();
    pip.on_close_pip(move || {
        s.pip_open.store(false, Ordering::Relaxed);
        s.engine.send(PlayerCommand::Stop);
        if let Some(pip_win) = s.pip.upgrade() {
            let _ = pip_win.hide();
        }
        if let Some(app) = s.ui.upgrade() {
            app.set_is_playing(false);
            app.set_player_status(SharedString::default());
        }
    });
}

fn bind_library_and_settings(ui: &AppWindow, state: &AppState) {
    let s = state.clone();
    ui.on_confirm_download(move |video_id, quality| {
        let vid = video_id.to_string();
        let meta = s.video_cache.lock().get(&vid).cloned();
        s.downloads.enqueue(vid, meta, quality.to_string());
    });

    let s = state.clone();
    ui.on_pause_resume_download(move |id| s.downloads.toggle_pause(&id.to_string()));

    let s = state.clone();
    ui.on_retry_download(move |id, video_id, quality| {
        let old_id = id.to_string();
        let vid = video_id.to_string();
        let meta = s.video_cache.lock().get(&vid).cloned().or_else(|| {
            s.db.list_downloads().ok().and_then(|list| {
                list.into_iter().find(|d| d.id == old_id).map(|d| VideoMetadata {
                    id: d.video_id,
                    title: d.title,
                    channel: d.channel,
                    duration: String::new(),
                    views: String::new(),
                    published: String::new(),
                    category: String::new(),
                    thumbnail_url: String::new(),
                    description: String::new(),
                })
            })
        });
        s.downloads.remove(&old_id);
        s.downloads.enqueue(vid, meta, quality.to_string());
    });

    let s = state.clone();
    ui.on_cancel_download(move |id| s.downloads.remove(&id.to_string()));

    let s = state.clone();
    ui.on_create_playlist(move |name| {
        let _ = s.db.create_playlist(&name.to_string(), "");
        if let Some(app) = s.ui.upgrade() {
            refresh_playlists_ui(&app, &s.db);
        }
    });

    let s = state.clone();
    ui.on_delete_playlist(move |id| {
        let _ = s.db.delete_playlist(&id.to_string());
        if let Some(app) = s.ui.upgrade() {
            refresh_playlists_ui(&app, &s.db);
        }
    });

    let s = state.clone();
    ui.on_add_to_playlist(move |video_id| {
        let _ = s.db.add_video_to_default_playlist(&video_id.to_string());
        if let Some(app) = s.ui.upgrade() {
            refresh_playlists_ui(&app, &s.db);
        }
    });

    let s = state.clone();
    ui.on_open_playlist(move |playlist_id| {
        if let Ok(items) = s.db.list_playlist_videos(&playlist_id.to_string()) {
            if let Some(first) = items.first() {
                if let Some(app) = s.ui.upgrade() {
                    app.invoke_play_video(SharedString::from(first.as_str()));
                }
            }
        }
    });

    let s = state.clone();
    ui.on_toggle_ambient_mode(move || {
        if let Some(app) = s.ui.upgrade() {
            let next = !app.get_ambient_mode();
            app.set_ambient_mode(next);
            save_theme_settings(&app, &s.db);
        }
    });

    let s = state.clone();
    ui.on_theme_preset_changed(move |_idx| {
        if let Some(app) = s.ui.upgrade() {
            save_theme_settings(&app, &s.db);
        }
    });

    let s = state.clone();
    ui.on_vibrancy_mode_changed(move |mode| {
        if let Some(app) = s.ui.upgrade() {
            apply_windows_glass(&app, &mode.to_string());
            save_theme_settings(&app, &s.db);
        }
    });

    let s = state.clone();
    ui.on_reset_algorithm_cache(move || {
        let _ = s.db.clear_watch_history();
        if let Some(app) = s.ui.upgrade() {
            app.set_watched_count(0);
            app.set_is_loading(true);
            app.set_settings_status(SharedString::from(
                "Algorithm cache cleared — feed reset to default YouTube recommendations.",
            ));
        }
        spawn_topic_feed(s.clone(), 0);
    });

    let s = state.clone();
    ui.on_clear_media_cache(move || {
        s.video_cache.lock().clear();
        s.manifest_cache.lock().clear();
        if let Some(app) = s.ui.upgrade() {
            app.set_is_loading(true);
            app.set_settings_status(SharedString::from(
                "Metadata and stream manifest cache cleared.",
            ));
        }
        spawn_topic_feed(s.clone(), 0);
    });
}

fn start_video_playback(s: AppState, vid: String) {
    if let Some(app) = s.ui.upgrade() {
        if let Some(meta) = s.video_cache.lock().get(&vid).cloned() {
            app.set_current_video(to_video_card(&meta, Image::default(), false));
            app.set_duration_text(SharedString::from(meta.duration.as_str()));
        }
        app.set_audio_only(false);
        app.set_video_frame(Image::default());
        app.set_playback_progress(0.0);
        app.set_current_time_text(SharedString::from("0:00"));
        app.set_selected_itag(0);
        app.set_related_videos(ModelRc::from(Rc::new(VecModel::from(Vec::new()))));
        app.set_player_status(SharedString::from("Resolving YouTube stream..."));
        app.set_dock_folded(true);
        app.set_player_open(true);
        app.set_is_playing(true);
    }

    s.rt.clone().spawn(async move {
        // 1. Check offline downloaded library first
        if let Ok(Some(dl)) = s.db.find_completed_download(&vid) {
            if Path::new(&dl.file_path).exists() {
                let is_audio = dl.file_path.to_lowercase().ends_with(".m4a")
                    || dl.format.eq_ignore_ascii_case("M4A")
                    || dl.quality.eq_ignore_ascii_case("Audio");

                s.engine.send(PlayerCommand::PlayLocalFile {
                    path: dl.file_path.clone(),
                    audio_only: is_audio,
                });

                let ui_c = s.ui.clone();
                let dl_quality = format!("Offline · {}", dl.quality);
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(app) = ui_c.upgrade() {
                        if app.get_current_video().id.as_str() != dl.video_id.as_str()
                            || app.get_current_video().title.is_empty()
                        {
                            app.set_current_video(VideoCardData {
                                id: SharedString::from(dl.video_id.as_str()),
                                title: SharedString::from(dl.title.as_str()),
                                channel: SharedString::from(dl.channel.as_str()),
                                duration: SharedString::default(),
                                views: SharedString::from("Offline Library"),
                                published: SharedString::default(),
                                category: SharedString::default(),
                                thumbnail: Image::default(),
                                is_offline: true,
                            });
                        }
                        app.set_selected_quality(SharedString::from(dl_quality.as_str()));
                        app.set_audio_only(is_audio);
                        app.set_player_open(true);
                        app.set_is_playing(true);
                    }
                });
                return;
            }
        }

        // 2. Resolve live YouTube stream via InnerTube
        let manifest = match s.client.fetch_player(&vid).await {
            Ok(m) => m,
            Err(err) => {
                let ui_c = s.ui.clone();
                let msg = format!("Stream resolution failed: {err}");
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(app) = ui_c.upgrade() {
                        app.set_player_status(SharedString::from(msg.as_str()));
                        app.set_is_playing(false);
                    }
                });
                return;
            }
        };

        // Prefer 720p adaptive H.264 MP4 + Original AAC audio for GPU decode
        let chosen_video = (!manifest.audio_tracks.is_empty())
            .then(|| {
                manifest
                    .formats
                    .iter()
                    .filter(|f| {
                        f.url.is_some()
                            && !f.is_progressive
                            && f.mime_type.contains("video/mp4")
                            && f.codecs.contains("avc1")
                    })
                    .min_by_key(|f| (f.height.unwrap_or(720) as i32 - 720).unsigned_abs())
            })
            .flatten()
            .or_else(|| {
                manifest.formats.iter().find(|f| {
                    f.url.is_some()
                        && f.is_progressive
                        && f.mime_type.contains("video/mp4")
                        && f.codecs.contains("avc1")
                })
            })
            .or_else(|| {
                manifest
                    .formats
                    .iter()
                    .find(|f| f.url.is_some() && f.mime_type.contains("video/mp4"))
            });

        let is_prog = chosen_video.map(|f| f.is_progressive).unwrap_or(false);
        let video_url = chosen_video.and_then(|f| f.url.clone());
        let video_len = chosen_video.and_then(|f| f.content_length);
        let itag = chosen_video.map(|f| f.itag as i32).unwrap_or(0);
        let height = chosen_video.and_then(|f| f.height).unwrap_or(720);
        let quality_label = chosen_video
            .map(|f| f.quality_label.clone())
            .unwrap_or_else(|| "HD MP4".to_string());

        let (audio_url, audio_len) = if is_prog {
            (None, None)
        } else {
            let tr = manifest.audio_tracks.first();
            (tr.map(|t| t.url.clone()), tr.and_then(|t| t.content_length))
        };
        let audio_label = manifest
            .audio_tracks
            .first()
            .map(|t| t.label.clone())
            .unwrap_or_else(|| "Original".to_string());

        *s.active_video_url.lock() = video_url.clone();
        *s.active_audio_idx.lock() = 0;
        s.manifest_cache.lock().insert(vid.clone(), manifest.clone());

        let meta = s
            .video_cache
            .lock()
            .get(&vid)
            .cloned()
            .unwrap_or_else(|| manifest.metadata.clone());
        let _ = s.db.record_watch(&meta.id, &meta.title, &meta.channel);

        if let Some(track_url) = manifest.playback_tracking_url.clone() {
            let c = s.client.clone();
            let ua = manifest.user_agent.clone();
            tokio::spawn(async move {
                c.ping_playback_tracking(&track_url, &ua).await;
            });
        }

        if video_url.is_some() || audio_url.is_some() {
            s.engine.send(PlayerCommand::PlayStream {
                video_id: vid.clone(),
                video_url,
                video_content_length: video_len,
                video_itag: itag.max(0) as u32,
                video_height: height,
                audio_url,
                audio_content_length: audio_len,
                user_agent: manifest.user_agent.clone(),
                client_used: manifest.client_used.clone(),
                audio_only: false,
            });
        } else {
            let ui_c = s.ui.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(app) = ui_c.upgrade() {
                    app.set_player_status(SharedString::from(
                        "YouTube returned no direct MP4 stream for this video.",
                    ));
                    app.set_is_playing(false);
                }
            });
        }

        let ui_formats: Vec<StreamFormatData> = manifest
            .formats
            .iter()
            .filter(|f| {
                f.url.is_some() && f.mime_type.contains("video/mp4") && f.codecs.contains("avc1")
            })
            .take(8)
            .map(|f| StreamFormatData {
                itag: f.itag as i32,
                quality_label: SharedString::from(f.quality_label.as_str()),
                mime_type: SharedString::from(f.mime_type.as_str()),
                codecs: SharedString::from(f.codecs.as_str()),
                bitrate_kbps: (f.bitrate / 1000) as i32,
                fps: f.fps.unwrap_or(30) as i32,
            })
            .collect();

        let ui_audio: Vec<AudioTrackData> = manifest
            .audio_tracks
            .iter()
            .enumerate()
            .map(|(i, t)| AudioTrackData {
                index: i as i32,
                label: SharedString::from(t.label.as_str()),
                language: SharedString::from(t.language.as_str()),
            })
            .collect();

        let thumb_buf = s.client.fetch_image(&meta.thumbnail_url).await;
        let watched = s.db.watch_history_count().unwrap_or(0) as i32;
        let ui_c = s.ui.clone();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(app) = ui_c.upgrade() {
                app.set_current_video(to_video_card(&meta, buf_to_image(thumb_buf), false));
                app.set_selected_quality(SharedString::from(quality_label.as_str()));
                app.set_selected_itag(itag);
                app.set_current_formats(ModelRc::from(Rc::new(VecModel::from(ui_formats))));
                app.set_selected_audio_label(SharedString::from(audio_label.as_str()));
                app.set_current_audio_tracks(ModelRc::from(Rc::new(VecModel::from(ui_audio))));
                app.set_duration_text(SharedString::from(meta.duration.as_str()));
                app.set_like_count_text(SharedString::from("..."));
                app.set_dislike_count_text(SharedString::from("..."));
                app.set_user_vote(0);
                app.set_comment_count_text(SharedString::default());
                app.set_comments_loading(true);
                app.set_current_comments(ModelRc::from(Rc::new(VecModel::from(Vec::new()))));
                app.set_watched_count(watched);
                app.set_player_open(true);
            }
        });

        // 3. Load Up Next + Likes/Comments concurrently in background
        let s_rel = s.clone();
        let vid_rel = vid.clone();
        tokio::spawn(async move {
            if let Ok(mut related) = s_rel.client.fetch_related_official(&vid_rel).await {
                related.truncate(12);
                {
                    let mut map = s_rel.video_cache.lock();
                    for v in &related {
                        map.insert(v.id.clone(), v.clone());
                    }
                }
                let thumbs = s_rel.client.fetch_thumbnails_parallel(&related).await;
                let pairs: Vec<(VideoMetadata, DecodedImage)> =
                    related.into_iter().zip(thumbs.into_iter()).collect();
                let ui_c = s_rel.ui.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(app) = ui_c.upgrade() {
                        if app.get_current_video().id.as_str() == vid_rel.as_str() {
                            let model: Vec<VideoCardData> = pairs
                                .into_iter()
                                .map(|(v, b)| to_video_card(&v, buf_to_image(b), false))
                                .collect();
                            app.set_related_videos(ModelRc::from(Rc::new(VecModel::from(model))));
                        }
                    }
                });
            }
        });

        let s_eng = s.clone();
        tokio::spawn(async move {
            if let Ok(eng) = s_eng.client.fetch_video_engagement(&vid).await {
                *s_eng.vote_totals.lock() = (eng.likes, eng.dislikes);
                let avatars = s_eng
                    .client
                    .fetch_comment_avatars_parallel(&eng.comments)
                    .await;
                let pairs: Vec<(VideoComment, DecodedImage)> =
                    eng.comments.into_iter().zip(avatars.into_iter()).collect();
                let ui_c = s_eng.ui.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(app) = ui_c.upgrade() {
                        app.set_like_count_text(SharedString::from(eng.like_text.as_str()));
                        app.set_dislike_count_text(SharedString::from(eng.dislike_text.as_str()));
                        app.set_like_ratio(eng.like_ratio);
                        app.set_comment_count_text(SharedString::from(
                            eng.comment_count_text.as_str(),
                        ));
                        let model: Vec<CommentData> = pairs
                            .into_iter()
                            .map(|(c, b)| CommentData {
                                id: SharedString::from(c.id.as_str()),
                                author: SharedString::from(c.author.as_str()),
                                text: SharedString::from(c.text.as_str()),
                                published: SharedString::from(c.published.as_str()),
                                likes: SharedString::from(c.likes.as_str()),
                                avatar: buf_to_image(b),
                            })
                            .collect();
                        app.set_current_comments(ModelRc::from(Rc::new(VecModel::from(model))));
                        app.set_comments_loading(false);
                    }
                });
            } else {
                let ui_c = s_eng.ui.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(app) = ui_c.upgrade() {
                        app.set_comments_loading(false);
                    }
                });
            }
        });
    });
}

fn spawn_search(s: AppState, query: String, filter_idx: i32) {
    if query.trim().is_empty() {
        return;
    }
    if let Some(app) = s.ui.upgrade() {
        app.set_is_loading(true);
    }
    let filter_name = match filter_idx {
        1 => "latest",
        2 => "channels",
        3 => "shorts",
        _ => "relevance",
    };

    s.rt.clone().spawn(async move {
        let (videos, channels) = s
            .client
            .search_with_filter(&query, filter_name)
            .await
            .unwrap_or_default();

        {
            let mut map = s.video_cache.lock();
            for v in &videos {
                map.insert(v.id.clone(), v.clone());
            }
        }

        // Push metadata immediately while thumbnails download in parallel
        let init_v = videos.clone();
        let init_c = channels.clone();
        let ui_imm = s.ui.clone();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(app) = ui_imm.upgrade() {
                set_search_models(
                    &app,
                    init_v.into_iter().map(|v| (v, None)).collect(),
                    init_c.into_iter().map(|c| (c, None)).collect(),
                );
            }
        });

        let (thumbs, avatars) = tokio::join!(
            s.client.fetch_thumbnails_parallel(&videos),
            s.client.fetch_channel_avatars_parallel(&channels),
        );
        let v_pairs = videos.into_iter().zip(thumbs.into_iter()).collect();
        let c_pairs = channels.into_iter().zip(avatars.into_iter()).collect();
        let ui_c = s.ui.clone();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(app) = ui_c.upgrade() {
                set_search_models(&app, v_pairs, c_pairs);
            }
        });
    });
}

fn spawn_topic_feed(s: AppState, topic_idx: i32) {
    s.rt.clone().spawn(async move {
        let videos = match topic_idx {
            1 => s.client.search("official music videos trending").await,
            2 => s.client.search("gaming gameplay trailers 2026").await,
            3 => s.client.search("technology hardware reviews science").await,
            4 => s.client.search("4k hdr cinema documentary nature").await,
            5 => s.client.search("video podcast full episode interview").await,
            _ => {
                let history = s.db.recent_watch_history(12).unwrap_or_default();
                let affinities = s.db.channel_affinities().unwrap_or_default();
                s.client.recommend_for_user(&history, &affinities).await
            }
        }
        .unwrap_or_default();

        {
            let mut map = s.video_cache.lock();
            for v in &videos {
                map.insert(v.id.clone(), v.clone());
            }
        }

        let init_v = videos.clone();
        let ui_imm = s.ui.clone();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(app) = ui_imm.upgrade() {
                let model: Vec<VideoCardData> = init_v
                    .iter()
                    .map(|v| to_video_card(v, Image::default(), false))
                    .collect();
                app.set_home_videos(ModelRc::from(Rc::new(VecModel::from(model))));
                app.set_is_loading(false);
            }
        });

        let thumbs = s.client.fetch_thumbnails_parallel(&videos).await;
        let pairs: Vec<(VideoMetadata, DecodedImage)> =
            videos.into_iter().zip(thumbs.into_iter()).collect();
        let ui_c = s.ui.clone();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(app) = ui_c.upgrade() {
                let model: Vec<VideoCardData> = pairs
                    .into_iter()
                    .map(|(v, b)| to_video_card(&v, buf_to_image(b), false))
                    .collect();
                app.set_home_videos(ModelRc::from(Rc::new(VecModel::from(model))));
                app.set_is_loading(false);
            }
        });
    });
}

fn apply_vote(s: &AppState, target: i32) {
    let Some(app) = s.ui.upgrade() else { return };
    let next = if app.get_user_vote() == target { 0 } else { target };
    app.set_user_vote(next);
    let (base_likes, base_dislikes) = *s.vote_totals.lock();
    let likes = base_likes + if next == 1 { 1 } else { 0 };
    let dislikes = base_dislikes + if next == -1 { 1 } else { 0 };
    app.set_like_count_text(SharedString::from(format_compact_count(likes)));
    app.set_dislike_count_text(SharedString::from(format_compact_count(dislikes)));
    if likes + dislikes > 0 {
        app.set_like_ratio(likes as f32 / (likes + dislikes) as f32);
    }
}

fn set_search_models(
    app: &AppWindow,
    videos: Vec<(VideoMetadata, DecodedImage)>,
    channels: Vec<(ChannelProfile, DecodedImage)>,
) {
    let v_model: Vec<VideoCardData> = videos
        .into_iter()
        .map(|(v, b)| to_video_card(&v, buf_to_image(b), false))
        .collect();
    let c_model: Vec<ChannelCardData> = channels
        .into_iter()
        .map(|(c, b)| ChannelCardData {
            id: SharedString::from(c.id.as_str()),
            name: SharedString::from(c.name.as_str()),
            handle: SharedString::from(c.handle.as_str()),
            subscribers: SharedString::from(c.subscribers.as_str()),
            description: SharedString::from(c.description.as_str()),
            avatar: buf_to_image(b),
        })
        .collect();
    app.set_search_results(ModelRc::from(Rc::new(VecModel::from(v_model))));
    app.set_search_channels(ModelRc::from(Rc::new(VecModel::from(c_model))));
    app.set_is_loading(false);
}

fn save_theme_settings(app: &AppWindow, db: &Database) {
    let _ = ThemeSettings {
        preset_index: app.global::<Theme>().get_preset_index(),
        vibrancy_mode: app.global::<Theme>().get_vibrancy_mode().to_string(),
        ambient_mode: app.get_ambient_mode(),
    }
    .save(db);
}

fn buf_to_image(buf: DecodedImage) -> Image {
    buf.map(Image::from_rgba8).unwrap_or_default()
}

fn apply_windows_glass(ui: &AppWindow, mode: &str) {
    #[cfg(target_os = "windows")]
    {
        let handle = ui.window().window_handle();
        match mode {
            "acrylic" => {
                let _ = window_vibrancy::clear_mica(&handle);
                let _ = window_vibrancy::apply_acrylic(&handle, Some((14, 18, 26, 220)));
            }
            "mica" => {
                let _ = window_vibrancy::clear_acrylic(&handle);
                let _ = window_vibrancy::apply_mica(&handle, Some(true));
            }
            _ => {
                let _ = window_vibrancy::clear_mica(&handle);
                let _ = window_vibrancy::clear_acrylic(&handle);
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (ui, mode);
    }
}

fn refresh_playlists_ui(app: &AppWindow, db: &Database) {
    if let Ok(list) = db.list_playlists() {
        let model: Vec<PlaylistData> = list
            .into_iter()
            .map(|p| PlaylistData {
                id: SharedString::from(p.id),
                name: SharedString::from(p.name),
                description: SharedString::from(p.description),
                video_count: p.video_count as i32,
            })
            .collect();
        app.set_playlists(ModelRc::from(Rc::new(VecModel::from(model))));
    }
}

pub fn refresh_downloads_ui(app: &AppWindow, db: &Database) {
    if let Ok(list) = db.list_downloads() {
        let active = list.iter().filter(|d| d.status == "downloading").count() as i32;
        let model: Vec<DownloadItemData> = list
            .into_iter()
            .map(|d| DownloadItemData {
                id: SharedString::from(d.id),
                video_id: SharedString::from(d.video_id),
                title: SharedString::from(d.title),
                channel: SharedString::from(d.channel),
                quality: SharedString::from(d.quality),
                format: SharedString::from(d.format),
                status: SharedString::from(d.status),
                progress: d.progress as f32,
                speed_text: SharedString::from(d.speed_text),
                size_text: SharedString::from(d.size_text),
                file_path: SharedString::from(d.file_path),
            })
            .collect();
        app.set_active_downloads(active);
        app.set_downloads(ModelRc::from(Rc::new(VecModel::from(model))));
    }
}

fn to_video_card(meta: &VideoMetadata, thumb: Image, is_offline: bool) -> VideoCardData {
    VideoCardData {
        id: SharedString::from(meta.id.as_str()),
        title: SharedString::from(meta.title.as_str()),
        channel: SharedString::from(meta.channel.as_str()),
        duration: SharedString::from(meta.duration.as_str()),
        views: SharedString::from(meta.views.as_str()),
        published: SharedString::from(meta.published.as_str()),
        category: SharedString::from(meta.category.as_str()),
        thumbnail: thumb,
        is_offline,
    }
}
