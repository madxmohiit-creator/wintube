#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod downloads;
mod innertube;
mod player;
mod storage;

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::Result;
use slint::{ComponentHandle, Image, ModelRc, SharedString, VecModel};

use crate::config::theme::ThemeSettings;
use crate::downloads::manager::DownloadManager;
use crate::innertube::client::{format_compact_count, DecodedImage, InnerTubeClient};
use crate::innertube::models::{PlayerManifest, VideoComment, VideoMetadata};
use crate::player::engine::{PlayerCommand, VideoEngine};
use crate::storage::db::Database;

slint::include_modules!();

fn main() -> Result<()> {
    let rt = Arc::new(
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()?,
    );

    let db = Arc::new(Database::open_default()?);
    let theme_settings = ThemeSettings::load(&db).unwrap_or_default();
    let innertube = Arc::new(InnerTubeClient::new()?);
    let video_cache: Arc<Mutex<HashMap<String, VideoMetadata>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let manifest_cache: Arc<Mutex<HashMap<String, PlayerManifest>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let vote_totals: Arc<Mutex<(u64, u64)>> = Arc::new(Mutex::new((0, 0)));
    let selected_video_url: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let selected_audio_idx: Arc<Mutex<usize>> = Arc::new(Mutex::new(0));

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

    let player_tx = VideoEngine::spawn(
        rt.clone(),
        innertube.clone(),
        ui_weak.clone(),
        pip_weak.clone(),
        pip_open.clone(),
    );
    let download_manager = Arc::new(DownloadManager::new(
        rt.clone(),
        db.clone(),
        innertube.clone(),
        ui_weak.clone(),
    ));

    refresh_playlists_ui(&ui, &db);
    refresh_downloads_ui(&ui, &db);

    // Fetch personalized YouTube recommendations (or public feed on first launch)
    spawn_home_feed(
        rt.clone(),
        db.clone(),
        innertube.clone(),
        video_cache.clone(),
        ui_weak.clone(),
    );

    {
        let rt_c = rt.clone();
        let db_c = db.clone();
        let client_c = innertube.clone();
        let cache_c = video_cache.clone();
        let ui_c = ui_weak.clone();
        ui.on_refresh_home(move || {
            let topic_idx = ui_c
                .upgrade()
                .map(|app| {
                    app.set_is_loading(true);
                    app.get_active_topic()
                })
                .unwrap_or(0);
            spawn_topic_feed(
                rt_c.clone(),
                db_c.clone(),
                client_c.clone(),
                cache_c.clone(),
                ui_c.clone(),
                topic_idx,
            );
        });
    }
    {
        let rt_c = rt.clone();
        let db_c = db.clone();
        let client_c = innertube.clone();
        let cache_c = video_cache.clone();
        let ui_c = ui_weak.clone();
        ui.on_select_topic(move |topic_idx| {
            if let Some(app) = ui_c.upgrade() {
                app.set_is_loading(true);
            }
            spawn_topic_feed(
                rt_c.clone(),
                db_c.clone(),
                client_c.clone(),
                cache_c.clone(),
                ui_c.clone(),
                topic_idx,
            );
        });
    }
    {
        let tx = player_tx.clone();
        let ui_c = ui_weak.clone();
        ui.on_close_player(move || {
            let _ = tx.send(PlayerCommand::Stop);
            if let Some(app) = ui_c.upgrade() {
                app.set_player_open(false);
                app.set_is_playing(false);
                app.set_dock_folded(false);
                app.set_player_status(SharedString::default());
            }
        });
    }

    // Live Direct YouTube Search (Most Relevant, Latest First, Channels, Shorts)
    {
        let rt_clone = rt.clone();
        let client = innertube.clone();
        let cache = video_cache.clone();
        let ui_handle = ui_weak.clone();

        ui.on_search_requested(move |query| {
            let filter_idx = ui_handle
                .upgrade()
                .map(|app| app.get_search_filter())
                .unwrap_or(0);
            spawn_search(
                rt_clone.clone(),
                client.clone(),
                cache.clone(),
                ui_handle.clone(),
                query.to_string(),
                filter_idx,
            );
        });
    }
    {
        let rt_clone = rt.clone();
        let client = innertube.clone();
        let cache = video_cache.clone();
        let ui_handle = ui_weak.clone();

        ui.on_search_filter_changed(move |filter_idx| {
            let query = ui_handle
                .upgrade()
                .map(|app| app.get_search_query().to_string())
                .unwrap_or_default();
            spawn_search(
                rt_clone.clone(),
                client.clone(),
                cache.clone(),
                ui_handle.clone(),
                query,
                filter_idx,
            );
        });
    }

    // Direct Video Playback (Offline archive -> Live YouTube InnerTube /player)
    {
        let rt_clone = rt.clone();
        let client = innertube.clone();
        let db_clone = db.clone();
        let cache = video_cache.clone();
        let fmt_cache = manifest_cache.clone();
        let votes_state = vote_totals.clone();
        let active_vid_url = selected_video_url.clone();
        let active_aud_idx = selected_audio_idx.clone();
        let player_tx = player_tx.clone();
        let ui_handle = ui_weak.clone();

        ui.on_play_video(move |video_id| {
            let vid = video_id.to_string();
            let client = client.clone();
            let db_clone = db_clone.clone();
            let cache = cache.clone();
            let fmt_cache = fmt_cache.clone();
            let votes_state = votes_state.clone();
            let active_vid_url = active_vid_url.clone();
            let active_aud_idx = active_aud_idx.clone();
            let player_tx = player_tx.clone();
            let ui_handle = ui_handle.clone();

            // Open player immediately with cached title, folded dock & resolving status
            if let Some(app) = ui_handle.upgrade() {
                if let Some(meta) = cache.lock().ok().and_then(|m| m.get(&vid).cloned()) {
                    app.set_current_video(to_video_card(&meta, Image::default(), false));
                    app.set_duration_text(SharedString::from(meta.duration.as_str()));
                }
                app.set_video_frame(Image::default());
                app.set_playback_progress(0.0);
                app.set_current_time_text(SharedString::from("0:00"));
                app.set_selected_itag(0);
                app.set_related_videos(ModelRc::from(Rc::new(VecModel::from(
                    Vec::<VideoCardData>::new(),
                ))));
                app.set_player_status(SharedString::from("Resolving YouTube stream..."));
                app.set_dock_folded(true);
                app.set_player_open(true);
                app.set_is_playing(true);
            }

            rt_clone.spawn(async move {
                if let Ok(Some(dl)) = db_clone.find_completed_download(&vid) {
                    let local_path = dl.file_path.clone();
                    if std::path::Path::new(&local_path).exists() {
                        let is_audio_file = local_path.to_lowercase().ends_with(".m4a")
                            || dl.format.eq_ignore_ascii_case("M4A")
                            || dl.quality.eq_ignore_ascii_case("Audio");

                        let (v_src, a_src) = if is_audio_file {
                            (None, Some(local_path.clone()))
                        } else {
                            let companion =
                                downloads::manager::companion_audio_path_for(&local_path).filter(
                                    |p| std::path::Path::new(p).exists(),
                                );
                            (Some(local_path.clone()), companion)
                        };

                        let _ = player_tx.send(PlayerCommand::LoadSource {
                            video_url: v_src,
                            audio_url: a_src,
                            video_len: None,
                            audio_len: None,
                            user_agent: String::new(),
                            title: dl.title.clone(),
                            video_id: None,
                            target_itag: 0,
                            target_height: 720,
                            client_used: None,
                        });

                        let dl_title = dl.title.clone();
                        let dl_channel = dl.channel.clone();
                        let dl_quality = format!("Offline · {}", dl.quality);
                        let dl_vid = dl.video_id.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(app) = ui_handle.upgrade() {
                                if app.get_current_video().id.as_str() != dl_vid.as_str()
                                    || app.get_current_video().title.is_empty()
                                {
                                    app.set_current_video(VideoCardData {
                                        id: SharedString::from(dl_vid.as_str()),
                                        title: SharedString::from(dl_title.as_str()),
                                        channel: SharedString::from(dl_channel.as_str()),
                                        duration: SharedString::default(),
                                        views: SharedString::from("Offline Library"),
                                        published: SharedString::default(),
                                        category: SharedString::default(),
                                        thumbnail: Image::default(),
                                        is_offline: true,
                                    });
                                }
                                app.set_selected_quality(SharedString::from(dl_quality.as_str()));
                                app.set_audio_only(is_audio_file);
                                app.set_player_open(true);
                                app.set_is_playing(true);
                            }
                        });
                        return;
                    }
                }

                let player_info = match client.fetch_player(&vid).await {
                    Ok(info) => info,
                    Err(err) => {
                        let msg = format!("Stream resolution failed: {err}");
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(app) = ui_handle.upgrade() {
                                app.set_player_status(SharedString::from(msg.as_str()));
                                app.set_is_playing(false);
                            }
                        });
                        return;
                    }
                };

                // With Windows Media Foundation GPU hardware decode, prefer crisp 720p H.264 adaptive
                // MP4 + Original AAC audio (avoids 360p progressive itag=18 throttling/403s and looks razor sharp),
                // falling back cleanly to progressive MP4 if no adaptive track is available.
                let has_audio_track = !player_info.audio_tracks.is_empty();
                let chosen_video = if has_audio_track {
                    player_info
                        .formats
                        .iter()
                        .filter(|f| {
                            f.url.is_some()
                                && !f.is_progressive
                                && f.mime_type.contains("video/mp4")
                                && f.codecs.contains("avc1")
                        })
                        .min_by_key(|f| {
                            let h = f.height.unwrap_or(720) as i32;
                            (h - 720).unsigned_abs()
                        })
                } else {
                    None
                }
                .or_else(|| {
                    player_info.formats.iter().find(|f| {
                        f.url.is_some()
                            && f.is_progressive
                            && f.mime_type.contains("video/mp4")
                            && f.codecs.contains("avc1")
                    })
                })
                .or_else(|| {
                    player_info
                        .formats
                        .iter()
                        .find(|f| f.url.is_some() && f.mime_type.contains("video/mp4"))
                });

                let chosen_video_is_progressive =
                    chosen_video.map(|f| f.is_progressive).unwrap_or(false);
                let chosen_video_url = chosen_video.and_then(|f| f.url.clone());
                let chosen_video_len = chosen_video.and_then(|f| f.content_length);
                let chosen_itag = chosen_video.map(|f| f.itag as i32).unwrap_or(0);
                let chosen_height = chosen_video.and_then(|f| f.height).unwrap_or(720);
                let chosen_quality_label = chosen_video
                    .map(|f| f.quality_label.clone())
                    .unwrap_or_else(|| "HD MP4".to_string());

                // Pick Original-priority AAC audio track (defeats regional auto-dubs)
                let chosen_audio_url = if chosen_video_is_progressive {
                    None
                } else {
                    player_info.audio_tracks.first().map(|t| t.url.clone())
                };
                let chosen_audio_len = if chosen_video_is_progressive {
                    None
                } else {
                    player_info.audio_tracks.first().and_then(|t| t.content_length)
                };
                let chosen_audio_label = player_info
                    .audio_tracks
                    .first()
                    .map(|t| t.label.clone())
                    .unwrap_or_else(|| "Original".to_string());

                if let Ok(mut u) = active_vid_url.lock() {
                    *u = chosen_video_url.clone();
                }
                if let Ok(mut idx) = active_aud_idx.lock() {
                    *idx = 0;
                }

                let ui_audio_tracks: Vec<AudioTrackData> = player_info
                    .audio_tracks
                    .iter()
                    .enumerate()
                    .map(|(i, t)| AudioTrackData {
                        index: i as i32,
                        label: SharedString::from(t.label.as_str()),
                        language: SharedString::from(t.language.as_str()),
                    })
                    .collect();

                let ui_formats: Vec<StreamFormatData> = player_info
                    .formats
                    .iter()
                    .filter(|f| {
                        f.url.is_some()
                            && f.mime_type.contains("video/mp4")
                            && f.codecs.contains("avc1")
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

                if let Ok(mut f_map) = fmt_cache.lock() {
                    f_map.insert(vid.clone(), player_info.clone());
                }

                let cached_meta = cache
                    .lock()
                    .ok()
                    .and_then(|m| m.get(&vid).cloned())
                    .unwrap_or(player_info.metadata.clone());

                let _ = db_clone.record_watch(
                    &cached_meta.id,
                    &cached_meta.title,
                    &cached_meta.channel,
                );

                // Fire playback telemetry ping asynchronously
                if let Some(track_url) = player_info.playback_tracking_url.clone() {
                    let c_ping = client.clone();
                    let ua_ping = player_info.user_agent.clone();
                    tokio::spawn(async move {
                        c_ping.ping_playback_tracking(&track_url, &ua_ping).await;
                    });
                }

                if chosen_video_url.is_some() || chosen_audio_url.is_some() {
                    let _ = player_tx.send(PlayerCommand::LoadSource {
                        video_url: chosen_video_url,
                        audio_url: chosen_audio_url,
                        video_len: chosen_video_len,
                        audio_len: chosen_audio_len,
                        user_agent: player_info.user_agent.clone(),
                        title: cached_meta.title.clone(),
                        video_id: Some(vid.clone()),
                        target_itag: chosen_itag.max(0) as u32,
                        target_height: chosen_height,
                        client_used: Some(player_info.client_used.clone()),
                    });
                } else {
                    let ui_err = ui_handle.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(app) = ui_err.upgrade() {
                            app.set_player_status(SharedString::from(
                                "YouTube returned no direct MP4 stream for this video.",
                            ));
                            app.set_is_playing(false);
                        }
                    });
                }

                let thumbs = client.fetch_thumbnails_parallel(&[cached_meta.clone()]).await;
                let thumb_buf = thumbs.into_iter().next().flatten();

                let ui_refresh = ui_handle.clone();
                let ui_engage = ui_handle.clone();
                let ui_related = ui_handle.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(app) = ui_handle.upgrade() {
                        let card = to_video_card(&cached_meta, buf_to_image(thumb_buf), false);
                        app.set_current_video(card);
                        app.set_selected_quality(SharedString::from(
                            chosen_quality_label.as_str(),
                        ));
                        app.set_selected_itag(chosen_itag);
                        app.set_current_formats(ModelRc::from(Rc::new(VecModel::from(
                            ui_formats,
                        ))));
                        app.set_selected_audio_label(SharedString::from(
                            chosen_audio_label.as_str(),
                        ));
                        app.set_current_audio_tracks(ModelRc::from(Rc::new(VecModel::from(
                            ui_audio_tracks,
                        ))));
                        app.set_duration_text(SharedString::from(
                            cached_meta.duration.as_str(),
                        ));
                        app.set_like_count_text(SharedString::from("..."));
                        app.set_dislike_count_text(SharedString::from("..."));
                        app.set_user_vote(0);
                        app.set_comment_count_text(SharedString::default());
                        app.set_comments_loading(true);
                        app.set_current_comments(ModelRc::from(Rc::new(VecModel::from(
                            Vec::<CommentData>::new(),
                        ))));
                        app.set_player_open(true);
                    }
                });

                // Fetch Up Next / Related YouTube videos asynchronously for the sidebar
                let client_rel = client.clone();
                let vid_rel = vid.clone();
                let cache_rel = cache.clone();
                tokio::spawn(async move {
                    if let Ok(mut related) = client_rel.fetch_related_official(&vid_rel).await {
                        related.truncate(12);
                        if let Ok(mut map) = cache_rel.lock() {
                            for v in &related {
                                map.insert(v.id.clone(), v.clone());
                            }
                        }
                        let rel_thumbs = client_rel.fetch_thumbnails_parallel(&related).await;
                        let rel_pairs: Vec<(VideoMetadata, DecodedImage)> =
                            related.into_iter().zip(rel_thumbs.into_iter()).collect();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(app) = ui_related.upgrade() {
                                if app.get_current_video().id.as_str() == vid_rel.as_str() {
                                    let model: Vec<VideoCardData> = rel_pairs
                                        .into_iter()
                                        .map(|(v, buf)| to_video_card(&v, buf_to_image(buf), false))
                                        .collect();
                                    app.set_related_videos(ModelRc::from(Rc::new(
                                        VecModel::from(model),
                                    )));
                                }
                            }
                        });
                    }
                });

                // Fetch live Likes, Dislikes & Comments asynchronously
                let client_engage = client.clone();
                let vid_engage = vid.clone();
                let votes_engage = votes_state.clone();
                tokio::spawn(async move {
                    if let Ok(eng) = client_engage.fetch_video_engagement(&vid_engage).await {
                        if let Ok(mut totals) = votes_engage.lock() {
                            *totals = (eng.likes, eng.dislikes);
                        }
                        let avatars = client_engage
                            .fetch_comment_avatars_parallel(&eng.comments)
                            .await;
                        let comment_pairs: Vec<(VideoComment, DecodedImage)> =
                            eng.comments.into_iter().zip(avatars.into_iter()).collect();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(app) = ui_engage.upgrade() {
                                app.set_like_count_text(SharedString::from(
                                    eng.like_text.as_str(),
                                ));
                                app.set_dislike_count_text(SharedString::from(
                                    eng.dislike_text.as_str(),
                                ));
                                app.set_like_ratio(eng.like_ratio);
                                app.set_comment_count_text(SharedString::from(
                                    eng.comment_count_text.as_str(),
                                ));
                                let model: Vec<CommentData> = comment_pairs
                                    .into_iter()
                                    .map(|(c, buf)| CommentData {
                                        id: SharedString::from(c.id.as_str()),
                                        author: SharedString::from(c.author.as_str()),
                                        text: SharedString::from(c.text.as_str()),
                                        published: SharedString::from(c.published.as_str()),
                                        likes: SharedString::from(c.likes.as_str()),
                                        avatar: buf_to_image(buf),
                                    })
                                    .collect();
                                app.set_current_comments(ModelRc::from(Rc::new(
                                    VecModel::from(model),
                                )));
                                app.set_comments_loading(false);
                            }
                        });
                    } else {
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(app) = ui_engage.upgrade() {
                                app.set_comments_loading(false);
                            }
                        });
                    }
                });

                // Update watch count in background
                let new_watched = db_clone.watch_history_count().unwrap_or(0) as i32;
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(app) = ui_refresh.upgrade() {
                        app.set_watched_count(new_watched);
                    }
                });
            });
        });
    }

    // Native In-App Channel View (zero external browser)
    {
        let rt_clone = rt.clone();
        let client = innertube.clone();
        let cache = video_cache.clone();
        let ui_handle = ui_weak.clone();

        ui.on_open_channel(move |channel_name| {
            let name = channel_name.to_string();
            if name.trim().is_empty() {
                return;
            }
            if let Some(app) = ui_handle.upgrade() {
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

            let client = client.clone();
            let cache = cache.clone();
            let ui_handle = ui_handle.clone();

            rt_clone.spawn(async move {
                if let Ok((profile, videos)) = client.fetch_channel(&name).await {
                    if let Ok(mut map) = cache.lock() {
                        for v in &videos {
                            map.insert(v.id.clone(), v.clone());
                        }
                    }
                    let avatar_buf = client.fetch_image(&profile.avatar_url).await;
                    let banner_buf = client.fetch_image(&profile.banner_url).await;
                    let thumbs = client.fetch_thumbnails_parallel(&videos).await;
                    let pairs: Vec<(VideoMetadata, DecodedImage)> =
                        videos.into_iter().zip(thumbs.into_iter()).collect();

                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(app) = ui_handle.upgrade() {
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
                                .map(|(v, buf)| to_video_card(&v, buf_to_image(buf), false))
                                .collect();
                            app.set_channel_videos(ModelRc::from(Rc::new(VecModel::from(model))));
                            app.set_channel_loading(false);
                        }
                    });
                } else {
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(app) = ui_handle.upgrade() {
                            app.set_channel_loading(false);
                        }
                    });
                }
            });
        });
    }

    // Playback transport & PiP
    {
        let tx = player_tx.clone();
        ui.on_toggle_play_pause(move || {
            let _ = tx.send(PlayerCommand::TogglePlayPause);
        });
    }
    {
        let tx = player_tx.clone();
        ui.on_toggle_mute(move || {
            let _ = tx.send(PlayerCommand::ToggleMute);
        });
    }
    {
        let tx = player_tx.clone();
        ui.on_toggle_audio_only(move || {
            let _ = tx.send(PlayerCommand::ToggleAudioOnly);
        });
    }
    {
        let votes = vote_totals.clone();
        let ui_handle = ui_weak.clone();
        ui.on_toggle_like(move || {
            if let Some(app) = ui_handle.upgrade() {
                let next_vote = if app.get_user_vote() == 1 { 0 } else { 1 };
                app.set_user_vote(next_vote);
                if let Ok(totals) = votes.lock() {
                    let likes = totals.0 + if next_vote == 1 { 1 } else { 0 };
                    let dislikes = totals.1;
                    app.set_like_count_text(SharedString::from(format_compact_count(likes)));
                    app.set_dislike_count_text(SharedString::from(format_compact_count(dislikes)));
                    let sum = likes + dislikes;
                    if sum > 0 {
                        app.set_like_ratio((likes as f32) / (sum as f32));
                    }
                }
            }
        });
    }
    {
        let votes = vote_totals.clone();
        let ui_handle = ui_weak.clone();
        ui.on_toggle_dislike(move || {
            if let Some(app) = ui_handle.upgrade() {
                let next_vote = if app.get_user_vote() == -1 { 0 } else { -1 };
                app.set_user_vote(next_vote);
                if let Ok(totals) = votes.lock() {
                    let likes = totals.0;
                    let dislikes = totals.1 + if next_vote == -1 { 1 } else { 0 };
                    app.set_like_count_text(SharedString::from(format_compact_count(likes)));
                    app.set_dislike_count_text(SharedString::from(format_compact_count(dislikes)));
                    let sum = likes + dislikes;
                    if sum > 0 {
                        app.set_like_ratio((likes as f32) / (sum as f32));
                    }
                }
            }
        });
    }
    {
        let tx = player_tx.clone();
        ui.on_seek_relative(move |delta| {
            let _ = tx.send(PlayerCommand::SeekRelative(delta as i64));
        });
    }
    {
        let tx = player_tx.clone();
        ui.on_seek_ratio(move |ratio| {
            let _ = tx.send(PlayerCommand::SeekRatio(ratio as f64));
        });
    }
    {
        let fmt_cache = manifest_cache.clone();
        let active_vid_url = selected_video_url.clone();
        let active_aud_idx = selected_audio_idx.clone();
        let tx = player_tx.clone();
        let ui_handle = ui_weak.clone();
        ui.on_select_quality(move |itag| {
            if let Some(app) = ui_handle.upgrade() {
                let vid = app.get_current_video().id.to_string();
                if let Ok(map) = fmt_cache.lock() {
                    if let Some(manifest) = map.get(&vid) {
                        if let Some(fmt) = manifest.formats.iter().find(|f| f.itag == itag as u32) {
                            app.set_selected_quality(SharedString::from(fmt.quality_label.as_str()));
                            app.set_selected_itag(itag);
                            if let Some(url) = &fmt.url {
                                if let Ok(mut u) = active_vid_url.lock() {
                                    *u = Some(url.clone());
                                }
                                let aud_idx = active_aud_idx.lock().map(|g| *g).unwrap_or(0);
                                let (audio_url, audio_len) = if fmt.is_progressive && aud_idx == 0 {
                                    (None, None)
                                } else {
                                    let tr = manifest
                                        .audio_tracks
                                        .get(aud_idx)
                                        .or_else(|| manifest.audio_tracks.first());
                                    (
                                        tr.map(|t| t.url.clone()),
                                        tr.and_then(|t| t.content_length),
                                    )
                                };
                                let _ = tx.send(PlayerCommand::LoadSource {
                                    video_url: Some(url.clone()),
                                    audio_url,
                                    video_len: fmt.content_length,
                                    audio_len,
                                    user_agent: manifest.user_agent.clone(),
                                    title: app.get_current_video().title.to_string(),
                                    video_id: Some(vid.clone()),
                                    target_itag: fmt.itag,
                                    target_height: fmt.height.unwrap_or(720),
                                    client_used: Some(manifest.client_used.clone()),
                                });
                            }
                        }
                    }
                }
            }
        });
    }
    {
        let fmt_cache = manifest_cache.clone();
        let active_vid_url = selected_video_url.clone();
        let active_aud_idx = selected_audio_idx.clone();
        let tx = player_tx.clone();
        let ui_handle = ui_weak.clone();
        ui.on_select_audio_track(move |idx| {
            if let Some(app) = ui_handle.upgrade() {
                let vid = app.get_current_video().id.to_string();
                if let Ok(map) = fmt_cache.lock() {
                    if let Some(manifest) = map.get(&vid) {
                        let i = idx.max(0) as usize;
                        if let Some(track) = manifest.audio_tracks.get(i) {
                            if let Ok(mut guard) = active_aud_idx.lock() {
                                *guard = i;
                            }
                            app.set_selected_audio_label(SharedString::from(track.label.as_str()));
                            let current_vid = active_vid_url
                                .lock()
                                .ok()
                                .and_then(|g| g.clone())
                                .or_else(|| {
                                    manifest
                                        .formats
                                        .iter()
                                        .find(|f| f.url.is_some() && f.mime_type.contains("video/mp4"))
                                        .and_then(|f| f.url.clone())
                                });
                            let _ = tx.send(PlayerCommand::LoadSource {
                                video_url: current_vid,
                                audio_url: Some(track.url.clone()),
                                video_len: None,
                                audio_len: track.content_length,
                                user_agent: manifest.user_agent.clone(),
                                title: app.get_current_video().title.to_string(),
                                video_id: Some(vid.clone()),
                                target_itag: app.get_selected_itag().max(0) as u32,
                                target_height: 720,
                                client_used: Some(manifest.client_used.clone()),
                            });
                        }
                    }
                }
            }
        });
    }

    // Native Always-on-Top PiP
    {
        let pip_handle = pip_weak.clone();
        let ui_handle = ui_weak.clone();
        let pip_flag = pip_open.clone();
        ui.on_open_pip(move || {
            if let (Some(app), Some(pip_win)) = (ui_handle.upgrade(), pip_handle.upgrade()) {
                pip_win.set_video_title(app.get_current_video().title);
                pip_win.set_is_playing(app.get_is_playing());
                app.set_player_open(false);
                app.set_dock_folded(false);
                pip_flag.store(true, Ordering::Relaxed);
                let _ = pip_win.show();
            }
        });
    }
    {
        let tx = player_tx.clone();
        pip.on_toggle_play(move || {
            let _ = tx.send(PlayerCommand::TogglePlayPause);
        });
    }
    {
        let pip_handle = pip_weak.clone();
        let ui_handle = ui_weak.clone();
        let pip_flag = pip_open.clone();
        pip.on_restore_main(move || {
            if let (Some(app), Some(pip_win)) = (ui_handle.upgrade(), pip_handle.upgrade()) {
                pip_flag.store(false, Ordering::Relaxed);
                let _ = pip_win.hide();
                app.set_dock_folded(true);
                app.set_player_open(true);
            }
        });
    }
    {
        let pip_handle = pip_weak.clone();
        let pip_flag = pip_open.clone();
        pip.on_close_pip(move || {
            pip_flag.store(false, Ordering::Relaxed);
            if let Some(pip_win) = pip_handle.upgrade() {
                let _ = pip_win.hide();
            }
        });
    }

    // Downloads (Telegram X Hold -> Slide -> Release bubble invokes confirm_download directly)
    {
        let dm = download_manager.clone();
        let cache = video_cache.clone();
        ui.on_confirm_download(move |video_id, quality| {
            let vid = video_id.to_string();
            let meta = cache.lock().ok().and_then(|m| m.get(&vid).cloned());
            dm.enqueue(vid, meta, quality.to_string());
        });
    }
    {
        let dm = download_manager.clone();
        ui.on_pause_resume_download(move |id| {
            dm.toggle_pause(&id.to_string());
        });
    }
    {
        let dm = download_manager.clone();
        let db_clone = db.clone();
        let cache = video_cache.clone();
        ui.on_retry_download(move |id, video_id, quality| {
            let old_id = id.to_string();
            let vid = video_id.to_string();
            let meta = cache
                .lock()
                .ok()
                .and_then(|m| m.get(&vid).cloned())
                .or_else(|| {
                    db_clone.list_downloads().ok().and_then(|list| {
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
            dm.remove(&old_id);
            dm.enqueue(vid, meta, quality.to_string());
        });
    }
    {
        let dm = download_manager.clone();
        ui.on_cancel_download(move |id| {
            dm.remove(&id.to_string());
        });
    }

    // Playlists
    {
        let db_clone = db.clone();
        let ui_handle = ui_weak.clone();
        ui.on_create_playlist(move |name| {
            let _ = db_clone.create_playlist(&name.to_string(), "");
            if let Some(app) = ui_handle.upgrade() {
                refresh_playlists_ui(&app, &db_clone);
            }
        });
    }
    {
        let db_clone = db.clone();
        let ui_handle = ui_weak.clone();
        ui.on_delete_playlist(move |id| {
            let _ = db_clone.delete_playlist(&id.to_string());
            if let Some(app) = ui_handle.upgrade() {
                refresh_playlists_ui(&app, &db_clone);
            }
        });
    }
    {
        let db_clone = db.clone();
        let ui_handle = ui_weak.clone();
        ui.on_add_to_playlist(move |video_id| {
            let _ = db_clone.add_video_to_default_playlist(&video_id.to_string());
            if let Some(app) = ui_handle.upgrade() {
                refresh_playlists_ui(&app, &db_clone);
            }
        });
    }
    {
        let db_clone = db.clone();
        let ui_handle = ui_weak.clone();
        ui.on_open_playlist(move |playlist_id| {
            if let Ok(items) = db_clone.list_playlist_videos(&playlist_id.to_string()) {
                if let Some(first) = items.first() {
                    if let Some(app) = ui_handle.upgrade() {
                        app.invoke_play_video(SharedString::from(first.as_str()));
                    }
                }
            }
        });
    }

    // Settings, Ambient Mode & Algorithm Cache Reset
    {
        let db_clone = db.clone();
        let ui_handle = ui_weak.clone();
        ui.on_toggle_ambient_mode(move || {
            if let Some(app) = ui_handle.upgrade() {
                let next = !app.get_ambient_mode();
                app.set_ambient_mode(next);
                let _ = ThemeSettings {
                    preset_index: app.global::<Theme>().get_preset_index(),
                    vibrancy_mode: app.global::<Theme>().get_vibrancy_mode().to_string(),
                    ambient_mode: next,
                }
                .save(&db_clone);
            }
        });
    }
    {
        let rt_clone = rt.clone();
        let db_clone = db.clone();
        let client = innertube.clone();
        let cache = video_cache.clone();
        let ui_handle = ui_weak.clone();
        ui.on_reset_algorithm_cache(move || {
            let _ = db_clone.clear_watch_history();
            if let Some(app) = ui_handle.upgrade() {
                app.set_watched_count(0);
                app.set_is_loading(true);
                app.set_settings_status(SharedString::from(
                    "Algorithm cache cleared — suggestions reset to default YouTube feed.",
                ));
            }
            spawn_home_feed(
                rt_clone.clone(),
                db_clone.clone(),
                client.clone(),
                cache.clone(),
                ui_handle.clone(),
            );
        });
    }
    {
        let rt_clone = rt.clone();
        let db_clone = db.clone();
        let client = innertube.clone();
        let v_cache = video_cache.clone();
        let f_cache = manifest_cache.clone();
        let ui_handle = ui_weak.clone();
        ui.on_clear_media_cache(move || {
            if let Ok(mut map) = v_cache.lock() {
                map.clear();
            }
            if let Ok(mut fmap) = f_cache.lock() {
                fmap.clear();
            }
            if let Some(app) = ui_handle.upgrade() {
                app.set_is_loading(true);
                app.set_settings_status(SharedString::from(
                    "Metadata and adaptive stream cache cleared.",
                ));
            }
            spawn_home_feed(
                rt_clone.clone(),
                db_clone.clone(),
                client.clone(),
                v_cache.clone(),
                ui_handle.clone(),
            );
        });
    }
    {
        let db_clone = db.clone();
        let ui_handle = ui_weak.clone();
        ui.on_theme_preset_changed(move |idx| {
            if let Some(app) = ui_handle.upgrade() {
                let mode = app.global::<Theme>().get_vibrancy_mode().to_string();
                let _ = ThemeSettings {
                    preset_index: idx,
                    vibrancy_mode: mode,
                    ambient_mode: app.get_ambient_mode(),
                }
                .save(&db_clone);
            }
        });
    }
    {
        let db_clone = db.clone();
        let ui_handle = ui_weak.clone();
        ui.on_vibrancy_mode_changed(move |mode| {
            if let Some(app) = ui_handle.upgrade() {
                let mode_str = mode.to_string();
                apply_windows_glass(&app, &mode_str);
                let _ = ThemeSettings {
                    preset_index: app.global::<Theme>().get_preset_index(),
                    vibrancy_mode: mode_str,
                    ambient_mode: app.get_ambient_mode(),
                }
                .save(&db_clone);
            }
        });
    }

    ui.run()?;
    Ok(())
}

fn spawn_search(
    rt: Arc<tokio::runtime::Runtime>,
    client: Arc<InnerTubeClient>,
    cache: Arc<Mutex<HashMap<String, VideoMetadata>>>,
    ui_handle: slint::Weak<AppWindow>,
    query_str: String,
    filter_idx: i32,
) {
    if query_str.trim().is_empty() {
        return;
    }
    if let Some(app) = ui_handle.upgrade() {
        app.set_is_loading(true);
    }
    let filter_name = match filter_idx {
        1 => "latest",
        2 => "channels",
        3 => "shorts",
        _ => "relevance",
    };

    rt.spawn(async move {
        let (videos, channels) = client
            .search_with_filter(&query_str, filter_name)
            .await
            .unwrap_or_default();

        if let Ok(mut map) = cache.lock() {
            for v in &videos {
                map.insert(v.id.clone(), v.clone());
            }
        }

        // Push metadata immediately so cards render without waiting for all image downloads
        let initial_videos = videos.clone();
        let initial_channels = channels.clone();
        let ui_immediate = ui_handle.clone();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(app) = ui_immediate.upgrade() {
                let v_model: Vec<VideoCardData> = initial_videos
                    .iter()
                    .map(|v| to_video_card(v, Image::default(), false))
                    .collect();
                let c_model: Vec<ChannelCardData> = initial_channels
                    .iter()
                    .map(|c| ChannelCardData {
                        id: SharedString::from(c.id.as_str()),
                        name: SharedString::from(c.name.as_str()),
                        handle: SharedString::from(c.handle.as_str()),
                        subscribers: SharedString::from(c.subscribers.as_str()),
                        description: SharedString::from(c.description.as_str()),
                        avatar: Image::default(),
                    })
                    .collect();
                app.set_search_results(ModelRc::from(Rc::new(VecModel::from(v_model))));
                app.set_search_channels(ModelRc::from(Rc::new(VecModel::from(c_model))));
                app.set_is_loading(false);
            }
        });

        let thumbs = client.fetch_thumbnails_parallel(&videos).await;
        let video_pairs: Vec<(VideoMetadata, DecodedImage)> =
            videos.into_iter().zip(thumbs.into_iter()).collect();
        let avatars = client.fetch_channel_avatars_parallel(&channels).await;
        let channel_pairs: Vec<(crate::innertube::models::ChannelProfile, DecodedImage)> =
            channels.into_iter().zip(avatars.into_iter()).collect();

        let _ = slint::invoke_from_event_loop(move || {
            if let Some(app) = ui_handle.upgrade() {
                let v_model: Vec<VideoCardData> = video_pairs
                    .into_iter()
                    .map(|(v, buf)| to_video_card(&v, buf_to_image(buf), false))
                    .collect();
                let c_model: Vec<ChannelCardData> = channel_pairs
                    .into_iter()
                    .map(|(c, buf)| ChannelCardData {
                        id: SharedString::from(c.id.as_str()),
                        name: SharedString::from(c.name.as_str()),
                        handle: SharedString::from(c.handle.as_str()),
                        subscribers: SharedString::from(c.subscribers.as_str()),
                        description: SharedString::from(c.description.as_str()),
                        avatar: buf_to_image(buf),
                    })
                    .collect();
                app.set_search_results(ModelRc::from(Rc::new(VecModel::from(v_model))));
                app.set_search_channels(ModelRc::from(Rc::new(VecModel::from(c_model))));
                app.set_is_loading(false);
            }
        });
    });
}

fn spawn_home_feed(
    rt: Arc<tokio::runtime::Runtime>,
    db: Arc<Database>,
    client: Arc<InnerTubeClient>,
    cache: Arc<Mutex<HashMap<String, VideoMetadata>>>,
    ui_handle: slint::Weak<AppWindow>,
) {
    spawn_topic_feed(rt, db, client, cache, ui_handle, 0);
}

fn spawn_topic_feed(
    rt: Arc<tokio::runtime::Runtime>,
    db: Arc<Database>,
    client: Arc<InnerTubeClient>,
    cache: Arc<Mutex<HashMap<String, VideoMetadata>>>,
    ui_handle: slint::Weak<AppWindow>,
    topic_idx: i32,
) {
    rt.spawn(async move {
        let videos = match topic_idx {
            1 => client
                .search("official music videos trending")
                .await
                .unwrap_or_default(),
            2 => client
                .search("gaming gameplay trailers 2026")
                .await
                .unwrap_or_default(),
            3 => client
                .search("technology hardware reviews science")
                .await
                .unwrap_or_default(),
            4 => client
                .search("4k hdr cinema documentary nature")
                .await
                .unwrap_or_default(),
            5 => client
                .search("video podcast full episode interview")
                .await
                .unwrap_or_default(),
            _ => {
                let history = db.recent_watch_history(12).unwrap_or_default();
                let affinities = db.channel_affinities().unwrap_or_default();
                client
                    .recommend_for_user(&history, &affinities)
                    .await
                    .unwrap_or_default()
            }
        };
        if let Ok(mut map) = cache.lock() {
            for v in &videos {
                map.insert(v.id.clone(), v.clone());
            }
        }

        // Push cards immediately so the YouTube feed appears right away while thumbnails decode
        let initial_videos = videos.clone();
        let ui_immediate = ui_handle.clone();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(app) = ui_immediate.upgrade() {
                let model: Vec<VideoCardData> = initial_videos
                    .iter()
                    .map(|v| to_video_card(v, Image::default(), false))
                    .collect();
                app.set_home_videos(ModelRc::from(Rc::new(VecModel::from(model))));
                app.set_is_loading(false);
            }
        });

        let thumbs = client.fetch_thumbnails_parallel(&videos).await;
        let pairs: Vec<(VideoMetadata, DecodedImage)> =
            videos.into_iter().zip(thumbs.into_iter()).collect();

        let _ = slint::invoke_from_event_loop(move || {
            if let Some(app) = ui_handle.upgrade() {
                let model: Vec<VideoCardData> = pairs
                    .into_iter()
                    .map(|(v, buf)| to_video_card(&v, buf_to_image(buf), false))
                    .collect();
                app.set_home_videos(ModelRc::from(Rc::new(VecModel::from(model))));
                app.set_is_loading(false);
            }
        });
    });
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
