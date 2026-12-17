#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod downloads;
mod innertube;
mod player;
mod storage;
mod tray;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use parking_lot::Mutex;
use slint::{
    CloseRequestResponse, ComponentHandle, Image, LogicalSize, ModelRc, PhysicalPosition,
    SharedString, VecModel, Weak,
};
use tokio::runtime::Runtime;

use crate::config::theme::{default_download_dir, ThemeSettings};
use crate::downloads::manager::{open_in_explorer, DownloadManager};
use crate::innertube::client::{DecodedImage, InnerTubeClient};
use crate::innertube::models::{
    CaptionCue, ChannelProfile, PlayerManifest, SponsorSegment, VideoChapter, VideoComment,
    VideoMetadata,
};
use crate::innertube::parser::{
    format_compact_count, parse_description_chapters, parse_duration_to_secs,
};
use crate::player::{audio::play_ui_chime, PlayerCommand, VideoEngine};
use crate::storage::db::Database;
use crate::tray::TrayEvent;

slint::include_modules!();

const SPEED_STEPS: [f32; 7] = [0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0];
const EQ_SHORT_LABELS: [&str; 5] = ["Flat", "Bass", "Vocal", "Cinema", "Night"];
const EQ_FULL_NAMES: [&str; 5] = ["Flat", "Bass Boost", "Vocal / Podcast", "Cinema", "Night Mode"];

#[derive(Debug, Clone, Copy)]
enum SleepTimerMode {
    Off,
    Until(Instant),
    EndOfVideo,
}

#[derive(Clone)]
struct AppState {
    rt: Arc<Runtime>,
    db: Arc<Database>,
    client: Arc<InnerTubeClient>,
    engine: VideoEngine,
    downloads: Arc<DownloadManager>,
    video_cache: Arc<Mutex<HashMap<String, VideoMetadata>>>,
    manifest_cache: Arc<Mutex<HashMap<String, PlayerManifest>>>,
    manifest_timestamps: Arc<Mutex<HashMap<String, Instant>>>,
    vote_totals: Arc<Mutex<(u64, u64)>>,
    active_video_id: Arc<Mutex<String>>,
    active_video_url: Arc<Mutex<Option<String>>>,
    active_audio_idx: Arc<Mutex<usize>>,
    speed_idx: Arc<Mutex<usize>>,
    active_sponsors: Arc<Mutex<Vec<SponsorSegment>>>,
    skipped_sponsors: Arc<Mutex<Vec<usize>>>,
    active_captions: Arc<Mutex<Vec<CaptionCue>>>,
    active_chapters: Arc<Mutex<Vec<VideoChapter>>>,
    active_related: Arc<Mutex<Vec<VideoMetadata>>>,
    play_queue: Arc<Mutex<Vec<VideoMetadata>>>,
    sponsorblock_enabled: Arc<AtomicBool>,
    sb_cats: Arc<Mutex<[bool; 5]>>,
    dearrow_enabled: Arc<AtomicBool>,
    eq_preset: Arc<AtomicU8>,
    loudness_norm: Arc<AtomicBool>,
    loop_enabled: Arc<AtomicBool>,
    ab_loop: Arc<Mutex<(Option<f64>, Option<f64>)>>,
    sleep_mode: Arc<Mutex<SleepTimerMode>>,
    resume_playback: Arc<AtomicBool>,
    autoplay_up_next: Arc<AtomicBool>,
    captions_enabled: Arc<AtomicBool>,
    minimize_to_tray: Arc<AtomicBool>,
    history_enabled: Arc<AtomicBool>,
    up_next_canceled: Arc<AtomicBool>,
    toast_seq: Arc<AtomicU64>,
    focus_mode: Arc<AtomicBool>,
    break_interval_mins: Arc<AtomicI32>,
    night_care_enabled: Arc<AtomicBool>,
    chime_enabled: Arc<AtomicBool>,
    speed_boost_active: Arc<AtomicBool>,
    pre_boost_speed_idx: Arc<Mutex<usize>>,
    session_videos_watched: Arc<AtomicU32>,
    continuous_watch_secs: Arc<AtomicU64>,
    total_session_watch_secs: Arc<AtomicU64>,
    completed_video_awarded: Arc<Mutex<String>>,
    ui: Weak<AppWindow>,
    pip: Weak<PipWindow>,
    pip_open: Arc<AtomicBool>,
    tray_guard: Arc<tray::TrayGuard>,
}

fn main() -> Result<()> {
    let rt = Arc::new(
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()?,
    );

    let db = Arc::new(Database::open_default()?);
    let settings = ThemeSettings::load(&db).unwrap_or_default();
    let client = Arc::new(InnerTubeClient::new()?);

    let ui = AppWindow::new()?;
    let pip = PipWindow::new()?;

    // Apply persisted appearance, dock, and feature toggles (with user-requested defaults)
    ui.global::<Theme>().set_preset_index(settings.preset_index);
    ui.global::<Theme>()
        .set_vibrancy_mode(SharedString::from(settings.vibrancy_mode.as_str()));
    ui.set_ambient_mode(settings.ambient_mode);
    ui.set_sponsorblock_enabled(settings.sponsorblock_enabled);
    ui.set_sb_sponsor(settings.sb_sponsor);
    ui.set_sb_intro(settings.sb_intro);
    ui.set_sb_outro(settings.sb_outro);
    ui.set_sb_selfpromo(settings.sb_selfpromo);
    ui.set_sb_interaction(settings.sb_interaction);
    ui.set_dearrow_enabled(settings.dearrow_enabled);
    let initial_eq = settings.eq_preset.clamp(0, 4);
    ui.set_eq_preset(initial_eq);
    ui.set_eq_preset_label(SharedString::from(EQ_SHORT_LABELS[initial_eq as usize]));
    ui.set_loudness_norm(settings.loudness_norm);
    ui.set_download_dir(SharedString::from(settings.download_dir.as_str()));
    ui.set_resume_playback(settings.resume_playback);
    ui.set_autoplay_up_next(settings.autoplay_up_next);
    ui.set_captions_enabled(settings.captions_enabled);
    ui.set_caption_font_size(settings.caption_font_size.clamp(14, 24));
    ui.set_minimize_to_tray(settings.minimize_to_tray);
    ui.set_history_enabled(settings.history_enabled);
    ui.set_volume(settings.volume.clamp(0.0, 1.0));
    ui.set_dock_width(settings.dock_width.clamp(440, 960));
    ui.set_dock_height(settings.dock_height.clamp(44, 84));
    ui.set_watched_count(db.watch_history_count().unwrap_or(0) as i32);
    ui.set_subscriptions_count(db.list_subscriptions().len() as i32);
    ui.set_focus_mode(settings.focus_mode);
    ui.set_break_interval_mins(settings.break_interval_mins);
    ui.set_night_care_enabled(settings.night_care_enabled);
    ui.set_chime_enabled(settings.chime_enabled);
    update_night_care_theme(&ui, settings.night_care_enabled);
    sync_wellbeing_ui(&ui, &db);

    ui.show()?;
    apply_windows_glass(&ui, &settings.vibrancy_mode);

    let ui_weak = ui.as_weak();
    let pip_weak = pip.as_weak();
    let pip_open = Arc::new(AtomicBool::new(false));

    let engine = VideoEngine::spawn(
        rt.clone(),
        client.clone(),
        ui_weak.clone(),
        pip_weak.clone(),
        pip_open.clone(),
        settings.volume.clamp(0.0, 1.0),
        initial_eq as u8,
        settings.loudness_norm,
    );
    let downloads = Arc::new(DownloadManager::new(
        rt.clone(),
        db.clone(),
        client.clone(),
        ui_weak.clone(),
    ));

    let (tray_tx, tray_rx) = tokio::sync::mpsc::unbounded_channel::<TrayEvent>();
    let tray_guard = Arc::new(tray::spawn(tray_tx));

    let state = AppState {
        rt,
        db,
        client,
        engine,
        downloads,
        video_cache: Arc::new(Mutex::new(HashMap::new())),
        manifest_cache: Arc::new(Mutex::new(HashMap::new())),
        manifest_timestamps: Arc::new(Mutex::new(HashMap::new())),
        vote_totals: Arc::new(Mutex::new((0, 0))),
        active_video_id: Arc::new(Mutex::new(String::new())),
        active_video_url: Arc::new(Mutex::new(None)),
        active_audio_idx: Arc::new(Mutex::new(0)),
        speed_idx: Arc::new(Mutex::new(2)), // 1.0x
        active_sponsors: Arc::new(Mutex::new(Vec::new())),
        skipped_sponsors: Arc::new(Mutex::new(Vec::new())),
        active_captions: Arc::new(Mutex::new(Vec::new())),
        active_chapters: Arc::new(Mutex::new(Vec::new())),
        active_related: Arc::new(Mutex::new(Vec::new())),
        play_queue: Arc::new(Mutex::new(Vec::new())),
        sponsorblock_enabled: Arc::new(AtomicBool::new(settings.sponsorblock_enabled)),
        sb_cats: Arc::new(Mutex::new([
            settings.sb_sponsor,
            settings.sb_intro,
            settings.sb_outro,
            settings.sb_selfpromo,
            settings.sb_interaction,
        ])),
        dearrow_enabled: Arc::new(AtomicBool::new(settings.dearrow_enabled)),
        eq_preset: Arc::new(AtomicU8::new(initial_eq as u8)),
        loudness_norm: Arc::new(AtomicBool::new(settings.loudness_norm)),
        loop_enabled: Arc::new(AtomicBool::new(false)),
        ab_loop: Arc::new(Mutex::new((None, None))),
        sleep_mode: Arc::new(Mutex::new(SleepTimerMode::Off)),
        resume_playback: Arc::new(AtomicBool::new(settings.resume_playback)),
        autoplay_up_next: Arc::new(AtomicBool::new(settings.autoplay_up_next)),
        captions_enabled: Arc::new(AtomicBool::new(settings.captions_enabled)),
        minimize_to_tray: Arc::new(AtomicBool::new(settings.minimize_to_tray)),
        history_enabled: Arc::new(AtomicBool::new(settings.history_enabled)),
        up_next_canceled: Arc::new(AtomicBool::new(false)),
        toast_seq: Arc::new(AtomicU64::new(0)),
        focus_mode: Arc::new(AtomicBool::new(settings.focus_mode)),
        break_interval_mins: Arc::new(AtomicI32::new(settings.break_interval_mins)),
        night_care_enabled: Arc::new(AtomicBool::new(settings.night_care_enabled)),
        chime_enabled: Arc::new(AtomicBool::new(settings.chime_enabled)),
        speed_boost_active: Arc::new(AtomicBool::new(false)),
        pre_boost_speed_idx: Arc::new(Mutex::new(2)),
        session_videos_watched: Arc::new(AtomicU32::new(0)),
        continuous_watch_secs: Arc::new(AtomicU64::new(0)),
        total_session_watch_secs: Arc::new(AtomicU64::new(0)),
        completed_video_awarded: Arc::new(Mutex::new(String::new())),
        ui: ui_weak,
        pip: pip_weak,
        pip_open,
        tray_guard,
    };

    refresh_playlists_ui(&ui, &state.db);
    refresh_downloads_ui(&ui, &state.db);
    refresh_search_history_ui(&ui, &state.db);
    spawn_topic_feed(state.clone(), 0);

    // Handle window close: either hide to System Tray (when enabled) or cleanly exit
    let s_close = state.clone();
    ui.window().on_close_requested(move || {
        save_current_resume_position(&s_close);
        if s_close.minimize_to_tray.load(Ordering::Relaxed) {
            CloseRequestResponse::HideWindow
        } else {
            s_close.engine.send(PlayerCommand::Stop);
            s_close.tray_guard.shutdown();
            let _ = slint::quit_event_loop();
            CloseRequestResponse::HideWindow
        }
    });

    bind_navigation_and_search(&ui, &state);
    bind_player_and_pip(&ui, &pip, &state);
    bind_library_and_settings(&ui, &state);
    spawn_tray_and_media_key_handler(state.clone(), tray_rx);
    spawn_playback_watcher(state.clone());

    slint::run_event_loop_until_quit()?;
    state.tray_guard.shutdown();
    Ok(())
}

fn spawn_tray_and_media_key_handler(
    s: AppState,
    mut rx: tokio::sync::mpsc::UnboundedReceiver<TrayEvent>,
) {
    s.rt.clone().spawn(async move {
        while let Some(ev) = rx.recv().await {
            match ev {
                TrayEvent::ShowWindow => {
                    let ui_c = s.ui.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(app) = ui_c.upgrade() {
                            let _ = app.show();
                        }
                    });
                }
                TrayEvent::TogglePlayPause => {
                    s.engine.send(PlayerCommand::TogglePause);
                }
                TrayEvent::NextTrack => {
                    play_next_video(s.clone());
                }
                TrayEvent::PrevTrack => {
                    s.engine.send(PlayerCommand::SeekToSecs(0.0));
                }
                TrayEvent::StopPlayback => {
                    save_current_resume_position(&s);
                    s.engine.send(PlayerCommand::Stop);
                    let ui_c = s.ui.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(app) = ui_c.upgrade() {
                            app.set_is_playing(false);
                        }
                    });
                }
                TrayEvent::QuitApp => {
                    save_current_resume_position(&s);
                    s.engine.send(PlayerCommand::Stop);
                    s.tray_guard.shutdown();
                    let _ = slint::invoke_from_event_loop(|| {
                        let _ = slint::quit_event_loop();
                    });
                    break;
                }
            }
        }
    });
}

/// Fast 62ms watcher for 16fps WASAPI audio spectrum + 250ms SponsorBlock/captions/resume/Up-Next + 1s Mindful Break & Night Care checks.
fn spawn_playback_watcher(s: AppState) {
    s.rt.clone().spawn(async move {
        let mut tick: u64 = 0;
        let mut last_caption = String::new();
        let mut last_chapter = String::new();
        let mut last_dur_secs: i32 = 0;
        let mut countdown_ticks: i32 = -1; // -1 = inactive, >0 = 250ms ticks remaining
        let mut last_spectrum_nonzero = false;

        loop {
            tokio::time::sleep(Duration::from_millis(62)).await;
            tick = tick.wrapping_add(1);

            let snap = s.engine.snapshot();

            // 62ms (~16fps) Live WASAPI Spectrum & Beat-Reactive Ambient Energy
            if snap.active && !snap.paused {
                let (energy, b) = s.engine.spectrum();
                last_spectrum_nonzero = energy > 0.004 || b.iter().any(|&v| v > 0.004);
                let ui_c = s.ui.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(app) = ui_c.upgrade() {
                        app.set_spectrum(SpectrumData {
                            b0: b[0],
                            b1: b[1],
                            b2: b[2],
                            b3: b[3],
                            b4: b[4],
                            b5: b[5],
                            b6: b[6],
                            b7: b[7],
                            b8: b[8],
                            b9: b[9],
                            b10: b[10],
                            b11: b[11],
                            energy,
                        });
                    }
                });
            } else if last_spectrum_nonzero {
                last_spectrum_nonzero = false;
                let ui_c = s.ui.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(app) = ui_c.upgrade() {
                        app.set_spectrum(SpectrumData::default());
                    }
                });
            }

            // Run remaining playback watchers on 250ms cadence (every 4th fast tick)
            if tick % 4 != 0 {
                continue;
            }
            let slow_tick = tick / 4;

            // Every ~1s: Track continuous session watch time, Break Reminder, & Night Care schedule
            if slow_tick % 4 == 0 {
                if slow_tick % 240 == 0 {
                    let nc_en = s.night_care_enabled.load(Ordering::Relaxed);
                    let ui_nc = s.ui.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(app) = ui_nc.upgrade() {
                            update_night_care_theme(&app, nc_en);
                        }
                    });
                }

                if snap.active && !snap.paused {
                    let total_s = s.total_session_watch_secs.fetch_add(1, Ordering::Relaxed) + 1;
                    let cont_s = s.continuous_watch_secs.fetch_add(1, Ordering::Relaxed) + 1;
                    let mins_total = (total_s / 60) as i32;
                    let break_mins = s.break_interval_mins.load(Ordering::Relaxed);
                    let trigger_break = break_mins > 0 && cont_s >= (break_mins as u64) * 60;

                    if trigger_break {
                        s.continuous_watch_secs.store(0, Ordering::Relaxed);
                        s.engine.send(PlayerCommand::TogglePause);
                        let vids = s.session_videos_watched.load(Ordering::Relaxed);
                        let saved_today = format_saved_secs(s.db.wellbeing_stats().sb_saved_today_secs);
                        let summary = format!(
                            "You've watched {mins_total} min ({vids} videos) this session, and SponsorBlock saved you {saved_today} today."
                        );
                        if s.chime_enabled.load(Ordering::Relaxed) {
                            play_ui_chime(0);
                        }
                        let ui_c = s.ui.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(app) = ui_c.upgrade() {
                                app.set_session_watch_mins(mins_total);
                                app.set_break_summary_text(SharedString::from(summary.as_str()));
                                app.set_break_overlay_open(true);
                            }
                        });
                    } else if total_s % 15 == 0 {
                        let ui_c = s.ui.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(app) = ui_c.upgrade() {
                                app.set_session_watch_mins(mins_total);
                            }
                        });
                    }
                }
            }

            // Sleep timer countdown tick
            let sleep_snapshot = *s.sleep_mode.lock();
            if let SleepTimerMode::Until(deadline) = sleep_snapshot {
                let now = Instant::now();
                if now >= deadline {
                    *s.sleep_mode.lock() = SleepTimerMode::Off;
                    let ui_c = s.ui.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(app) = ui_c.upgrade() {
                            app.set_sleep_timer_label(SharedString::default());
                        }
                    });
                    if snap.active && !snap.paused {
                        s.engine.send(PlayerCommand::TogglePause);
                        show_player_toast(&s, "Sleep timer finished — playback paused".to_string());
                    }
                } else if slow_tick % 4 == 0 {
                    let rem = deadline.saturating_duration_since(now).as_secs();
                    let lbl = format!("{}:{:02}", rem / 60, rem % 60);
                    let ui_c = s.ui.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(app) = ui_c.upgrade() {
                            app.set_sleep_timer_label(SharedString::from(lbl.as_str()));
                        }
                    });
                }
            }

            if !snap.active {
                if countdown_ticks >= 0 {
                    countdown_ticks = -1;
                    let ui_c = s.ui.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(app) = ui_c.upgrade() {
                            app.set_up_next_countdown(0);
                            app.set_up_next_title(SharedString::default());
                        }
                    });
                }
                if !last_caption.is_empty() {
                    last_caption.clear();
                    let ui_c = s.ui.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(app) = ui_c.upgrade() {
                            app.set_active_caption_text(SharedString::default());
                        }
                    });
                }
                continue;
            }

            let pos_ms = snap.position_ms;
            let pos_secs = pos_ms as f64 / 1000.0;
            let dur_secs = snap.duration_secs.max(1.0);
            let dur_i32 = dur_secs.round() as i32;

            if dur_i32 > 1 && dur_i32 != last_dur_secs {
                last_dur_secs = dur_i32;
                let ui_c = s.ui.clone();
                let segs_snapshot = s.active_sponsors.lock().clone();
                let chaps_snapshot = s.active_chapters.lock().clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(app) = ui_c.upgrade() {
                        app.set_duration_secs(dur_i32);
                        if !segs_snapshot.is_empty() {
                            let ui_segs = map_sponsor_segments(&segs_snapshot, dur_secs);
                            app.set_sponsor_segments(ModelRc::from(Rc::new(VecModel::from(ui_segs))));
                        }
                        if !chaps_snapshot.is_empty() {
                            let ui_chaps = map_chapters(&chaps_snapshot, dur_secs);
                            app.set_video_chapters(ModelRc::from(Rc::new(VecModel::from(ui_chaps))));
                        }
                    }
                });
            }

            // 1. SponsorBlock Auto-Skip + Time Saved Today Tracker
            if s.sponsorblock_enabled.load(Ordering::Relaxed) && !snap.paused {
                let skip_target = {
                    let segs = s.active_sponsors.lock();
                    let mut skipped = s.skipped_sponsors.lock();
                    let mut found = None;
                    for (idx, seg) in segs.iter().enumerate() {
                        if pos_secs >= seg.start_secs
                            && pos_secs < (seg.end_secs - 0.6)
                            && !skipped.contains(&idx)
                        {
                            skipped.push(idx);
                            let saved = (seg.end_secs - seg.start_secs).round().max(1.0) as u64;
                            let label = match seg.category.as_str() {
                                "sponsor" => "Sponsor",
                                "intro" => "Intro",
                                "outro" => "Outro",
                                "selfpromo" => "Self-Promo",
                                "interaction" => "Reminder",
                                _ => "Segment",
                            };
                            found = Some((seg.end_secs, saved, format!("Skipped {label} (+{saved}s)")));
                            break;
                        }
                    }
                    found
                };

                if let Some((target_secs, saved_secs, toast)) = skip_target {
                    s.engine.send(PlayerCommand::SeekToSecs(target_secs));
                    show_player_toast(&s, toast);
                    if let Ok((stats, unlock_msg)) = s.db.record_sb_saved(saved_secs) {
                        let ui_c = s.ui.clone();
                        let saved_str = format_saved_secs(stats.sb_saved_today_secs);
                        let sakura = stats.is_sakura_unlocked();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(app) = ui_c.upgrade() {
                                app.set_sb_saved_today_text(SharedString::from(saved_str.as_str()));
                                app.set_sakura_unlocked(sakura);
                            }
                        });
                        if let Some(msg) = unlock_msg {
                            if s.chime_enabled.load(Ordering::Relaxed) {
                                play_ui_chime(2);
                            }
                            show_celebration(s.rt.handle(), &s.ui, msg.to_string());
                        }
                    }
                }
            }

            // 1b. Completed Video Milestone Tracker (>= 85% watched)
            if dur_secs > 15.0 && (pos_secs / dur_secs >= 0.85 || snap.eof) {
                let vid = s.active_video_id.lock().clone();
                if !vid.is_empty() && *s.completed_video_awarded.lock() != vid {
                    *s.completed_video_awarded.lock() = vid;
                    if let Ok((stats, unlock_msg)) = s.db.record_video_completed() {
                        let ui_c = s.ui.clone();
                        let vcount = stats.videos_completed as i32;
                        let emerald = stats.is_emerald_unlocked();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(app) = ui_c.upgrade() {
                                app.set_videos_completed(vcount);
                                app.set_emerald_unlocked(emerald);
                            }
                        });
                        if let Some(msg) = unlock_msg {
                            if s.chime_enabled.load(Ordering::Relaxed) {
                                play_ui_chime(2);
                            }
                            show_celebration(s.rt.handle(), &s.ui, msg.to_string());
                        }
                    }
                }
            }

            // 2. Live Closed Captions
            if s.captions_enabled.load(Ordering::Relaxed) {
                let cur_cap = {
                    let cues = s.active_captions.lock();
                    cues.iter()
                        .find(|c| pos_ms >= c.start_ms && pos_ms <= c.end_ms)
                        .map(|c| c.text.clone())
                        .unwrap_or_default()
                };
                if cur_cap != last_caption {
                    last_caption = cur_cap.clone();
                    let ui_c = s.ui.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(app) = ui_c.upgrade() {
                            app.set_active_caption_text(SharedString::from(cur_cap.as_str()));
                        }
                    });
                }
            } else if !last_caption.is_empty() {
                last_caption.clear();
                let ui_c = s.ui.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(app) = ui_c.upgrade() {
                        app.set_active_caption_text(SharedString::default());
                    }
                });
            }

            // 3. Active Chapter indicator
            {
                let cur_ch = {
                    let chaps = s.active_chapters.lock();
                    chaps
                        .iter()
                        .rev()
                        .find(|c| pos_secs >= c.start_secs as f64)
                        .map(|c| c.title.clone())
                        .unwrap_or_default()
                };
                if cur_ch != last_chapter {
                    last_chapter = cur_ch.clone();
                    let ui_c = s.ui.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(app) = ui_c.upgrade() {
                            app.set_active_chapter_title(SharedString::from(cur_ch.as_str()));
                        }
                    });
                }
            }

            // 4. Periodic Resume-Where-You-Left-Off persistence (every 3 seconds)
            if slow_tick % 12 == 0 && s.resume_playback.load(Ordering::Relaxed) && dur_secs > 15.0 {
                let vid = s.active_video_id.lock().clone();
                if !vid.is_empty() {
                    if pos_secs / dur_secs >= 0.95 {
                        let _ = s.db.clear_resume_position(&vid);
                    } else if pos_secs >= 5.0 {
                        let _ = s.db.save_resume_position(&vid, pos_secs as u64);
                    }
                }
            }

            // 4b. A-B Loop enforcement
            if !snap.paused {
                let ab = *s.ab_loop.lock();
                if let (Some(a), Some(b)) = ab {
                    if b > a + 0.5 && (pos_secs >= b - 0.15 || snap.eof) {
                        s.engine.send(PlayerCommand::SeekToSecs(a));
                        continue;
                    }
                }
            }

            // 5. End-of-video actions: Sleep Timer (EndOfVideo) -> Loop Video -> Auto-Play Up Next
            let near_end = snap.eof || (dur_secs > 12.0 && pos_secs >= dur_secs - 0.8 && !snap.paused);
            if near_end && matches!(*s.sleep_mode.lock(), SleepTimerMode::EndOfVideo) {
                *s.sleep_mode.lock() = SleepTimerMode::Off;
                let ui_c = s.ui.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(app) = ui_c.upgrade() {
                        app.set_sleep_timer_label(SharedString::default());
                    }
                });
                if !snap.paused {
                    s.engine.send(PlayerCommand::TogglePause);
                }
                show_player_toast(&s, "Sleep timer paused at end of video".to_string());
                continue;
            }

            if near_end && s.loop_enabled.load(Ordering::Relaxed) {
                s.skipped_sponsors.lock().clear();
                s.engine.send(PlayerCommand::SeekToSecs(0.0));
                continue;
            }

            if near_end
                && s.autoplay_up_next.load(Ordering::Relaxed)
                && !s.up_next_canceled.load(Ordering::Relaxed)
            {
                if countdown_ticks < 0 {
                    if let Some(next_meta) = peek_next_video(&s) {
                        countdown_ticks = 20; // 5.0 seconds (20 * 250ms)
                        let title = next_meta.title;
                        let ui_c = s.ui.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(app) = ui_c.upgrade() {
                                app.set_up_next_title(SharedString::from(title.as_str()));
                                app.set_up_next_countdown(5);
                            }
                        });
                    }
                } else if countdown_ticks > 0 {
                    countdown_ticks -= 1;
                    let secs_left = (countdown_ticks + 3) / 4;
                    if countdown_ticks == 0 {
                        countdown_ticks = -1;
                        let ui_c = s.ui.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(app) = ui_c.upgrade() {
                                app.set_up_next_countdown(0);
                                app.set_up_next_title(SharedString::default());
                            }
                        });
                        play_next_video(s.clone());
                    } else if countdown_ticks % 4 == 0 {
                        let ui_c = s.ui.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(app) = ui_c.upgrade() {
                                app.set_up_next_countdown(secs_left);
                            }
                        });
                    }
                }
            } else if countdown_ticks >= 0 {
                countdown_ticks = -1;
                let ui_c = s.ui.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(app) = ui_c.upgrade() {
                        app.set_up_next_countdown(0);
                        app.set_up_next_title(SharedString::default());
                    }
                });
            }
        }
    });
}

fn show_player_toast(s: &AppState, msg: String) {
    let seq = s.toast_seq.fetch_add(1, Ordering::AcqRel) + 1;
    let ui_c = s.ui.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(app) = ui_c.upgrade() {
            app.set_player_toast(SharedString::from(msg.as_str()));
        }
    });
    let seq_ref = s.toast_seq.clone();
    let ui_clear = s.ui.clone();
    s.rt.spawn(async move {
        tokio::time::sleep(Duration::from_millis(3200)).await;
        if seq_ref.load(Ordering::Acquire) == seq {
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(app) = ui_clear.upgrade() {
                    app.set_player_toast(SharedString::default());
                }
            });
        }
    });
}

fn save_current_resume_position(s: &AppState) {
    if !s.resume_playback.load(Ordering::Relaxed) {
        return;
    }
    let snap = s.engine.snapshot();
    if !snap.active || snap.duration_secs <= 15.0 {
        return;
    }
    let vid = s.active_video_id.lock().clone();
    if vid.is_empty() {
        return;
    }
    let pos_secs = snap.position_ms as f64 / 1000.0;
    if pos_secs / snap.duration_secs >= 0.95 {
        let _ = s.db.clear_resume_position(&vid);
    } else if pos_secs >= 5.0 {
        let _ = s.db.save_resume_position(&vid, pos_secs as u64);
    }
}

fn peek_next_video(s: &AppState) -> Option<VideoMetadata> {
    if let Some(first) = s.play_queue.lock().first().cloned() {
        return Some(first);
    }
    s.active_related.lock().first().cloned()
}

fn play_next_video(s: AppState) {
    let next_from_queue = {
        let mut q = s.play_queue.lock();
        if !q.is_empty() {
            Some(q.remove(0))
        } else {
            None
        }
    };
    if let Some(next) = next_from_queue {
        refresh_queue_ui(&s);
        start_video_playback(s, next.id);
        return;
    }
    let next_rel = s.active_related.lock().first().cloned();
    if let Some(rel) = next_rel {
        start_video_playback(s, rel.id);
    }
}

static CELEBRATION_SEQ: AtomicU64 = AtomicU64::new(0);

pub fn show_celebration(rt: &tokio::runtime::Handle, ui_weak: &Weak<AppWindow>, msg: String) {
    let seq = CELEBRATION_SEQ.fetch_add(1, Ordering::AcqRel) + 1;
    let ui_c = ui_weak.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(app) = ui_c.upgrade() {
            app.set_celebration_text(SharedString::from(msg.as_str()));
        }
    });
    let ui_clear = ui_weak.clone();
    rt.spawn(async move {
        tokio::time::sleep(Duration::from_millis(3600)).await;
        if CELEBRATION_SEQ.load(Ordering::Acquire) == seq {
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(app) = ui_clear.upgrade() {
                    app.set_celebration_text(SharedString::default());
                }
            });
        }
    });
}

fn format_saved_secs(secs: u64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        let m = secs / 60;
        let rem = secs % 60;
        if rem == 0 {
            format!("{m}m")
        } else {
            format!("{m}m {rem}s")
        }
    } else {
        let h = secs / 3600;
        let m = (secs % 3600) / 60;
        format!("{h}h {m}m")
    }
}

fn local_hour_24() -> u32 {
    #[cfg(target_os = "windows")]
    unsafe {
        let st = windows::Win32::System::SystemInformation::GetLocalTime();
        return st.wHour as u32;
    }
    #[cfg(not(target_os = "windows"))]
    {
        12
    }
}

fn update_night_care_theme(app: &AppWindow, enabled: bool) {
    let h = local_hour_24();
    let active = enabled && (h >= 22 || h < 6);
    app.global::<Theme>().set_night_care_active(active);
}

fn sync_wellbeing_ui(app: &AppWindow, db: &Database) {
    let stats = db.wellbeing_stats();
    app.set_streak_days(stats.watch_streak_days as i32);
    app.set_videos_completed(stats.videos_completed as i32);
    app.set_downloads_completed(stats.downloads_completed as i32);
    app.set_emerald_unlocked(stats.is_emerald_unlocked());
    app.set_sakura_unlocked(stats.is_sakura_unlocked());
    app.set_sb_saved_today_text(SharedString::from(
        format_saved_secs(stats.sb_saved_today_secs).as_str(),
    ));
}

fn refresh_queue_ui(s: &AppState) {
    let (items, total_secs) = {
        let q = s.play_queue.lock();
        let mut secs_sum: u64 = 0;
        let list: Vec<QueueItemData> = q
            .iter()
            .map(|v| {
                secs_sum += parse_duration_to_secs(&v.duration);
                QueueItemData {
                    id: SharedString::from(v.id.as_str()),
                    title: SharedString::from(v.title.as_str()),
                    channel: SharedString::from(v.channel.as_str()),
                    duration: SharedString::from(v.duration.as_str()),
                }
            })
            .collect();
        (list, secs_sum)
    };
    let total_label = if total_secs == 0 || items.is_empty() {
        String::new()
    } else {
        let mins = (total_secs + 30) / 60;
        if mins >= 60 {
            format!("{}h {}m total", mins / 60, mins % 60)
        } else {
            format!("{mins}m total")
        }
    };
    let ui_c = s.ui.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(app) = ui_c.upgrade() {
            app.set_queue_total_text(SharedString::from(total_label.as_str()));
            app.set_queue_items(ModelRc::from(Rc::new(VecModel::from(items))));
        }
    });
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
    ui.on_toggle_focus_mode(move || {
        if let Some(app) = s.ui.upgrade() {
            let next = !app.get_focus_mode();
            app.set_focus_mode(next);
            s.focus_mode.store(next, Ordering::Relaxed);
            save_theme_settings(&app, &s.db);
            if app.get_active_topic() == 0 {
                app.set_is_loading(true);
                spawn_topic_feed(s.clone(), 0);
            }
            if s.chime_enabled.load(Ordering::Relaxed) {
                play_ui_chime(0);
            }
            show_celebration(
                s.rt.handle(),
                &s.ui,
                if next {
                    "Focus Mode On: Today's 6 Calm Picks".to_string()
                } else {
                    "Full Discovery Feed Restored".to_string()
                },
            );
        }
    });

    let s = state.clone();
    ui.on_play_mood_roulette(move |mood_idx| {
        let s_run = s.clone();
        if let Some(app) = s.ui.upgrade() {
            app.set_player_toast(SharedString::from("Rolling Mood Roulette..."));
        }
        s.rt.clone().spawn(async move {
            let seed = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs() as usize)
                .unwrap_or(0);
            let query = match mood_idx {
                1 => "5 minute fascinating science explainer documentary",
                2 => "lofi hip hop beats chill study relax mix",
                3 => "deep dive software engineering hardware documentary",
                4 => "acoustic live music session studio mix",
                _ => {
                    const SURPRISE_QUERIES: [&str; 5] = [
                        "fascinating short documentary engineering",
                        "4k relaxing ambient nature cinematography",
                        "mind blowing math space visual explainer",
                        "cozy indie acoustic session live",
                        "creative hardware restoration build",
                    ];
                    SURPRISE_QUERIES[seed % SURPRISE_QUERIES.len()]
                }
            };
            let results = s_run.client.search(query).await.unwrap_or_default();
            let watched: Vec<String> = s_run
                .db
                .recent_watch_history(24)
                .unwrap_or_default()
                .into_iter()
                .map(|h| h.video_id)
                .collect();
            let candidates: Vec<VideoMetadata> = results
                .iter()
                .filter(|v| !watched.iter().any(|w| w == &v.id))
                .cloned()
                .collect();
            let pool = if candidates.is_empty() { results } else { candidates };
            if let Some(pick) = pool.get(seed % pool.len().max(1)).cloned() {
                s_run.video_cache.lock().insert(pick.id.clone(), pick.clone());
                if s_run.chime_enabled.load(Ordering::Relaxed) {
                    play_ui_chime(0);
                }
                let ui_c = s_run.ui.clone();
                let s_play = s_run.clone();
                let title = pick.title.clone();
                let vid = pick.id.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(_app) = ui_c.upgrade() {
                        start_video_playback(s_play, vid);
                    }
                });
                show_celebration(s_run.rt.handle(), &s_run.ui, format!("Mood Pick: {title}"));
            } else {
                show_player_toast(&s_run, "No Mood Roulette matches right now".to_string());
            }
        });
    });

    let s = state.clone();
    ui.on_search_requested(move |query| {
        let q = query.to_string();
        if !q.trim().is_empty() && s.history_enabled.load(Ordering::Relaxed) {
            let _ = s.db.record_search(&q);
            if let Some(app) = s.ui.upgrade() {
                refresh_search_history_ui(&app, &s.db);
            }
        }
        let filter = s.ui.upgrade().map(|a| a.get_search_filter()).unwrap_or(0);
        spawn_search(s.clone(), q, filter);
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
    ui.on_remove_search_history(move |query| {
        let _ = s.db.remove_search_history(&query.to_string());
        if let Some(app) = s.ui.upgrade() {
            refresh_search_history_ui(&app, &s.db);
        }
    });

    // Quick-open YouTube URL or Video ID from Windows Clipboard (Ctrl+V or Paste Link button)
    let s = state.clone();
    ui.on_paste_youtube_link(move || {
        let Some(clip) = read_clipboard_text() else {
            show_player_toast(&s, "Clipboard is empty".to_string());
            return;
        };
        let trimmed = clip.trim();
        if trimmed.is_empty() {
            show_player_toast(&s, "Clipboard is empty".to_string());
            return;
        }
        if let Some(vid) = extract_youtube_video_id(trimmed) {
            show_player_toast(&s, format!("Opening video {vid}..."));
            start_video_playback(s.clone(), vid);
        } else if let Some(app) = s.ui.upgrade() {
            let clean_q: String = trimmed.chars().take(120).collect();
            app.set_player_open(false);
            app.set_channel_open(false);
            app.set_active_tab(1);
            app.set_search_query(SharedString::from(clean_q.as_str()));
            spawn_search(s.clone(), clean_q, app.get_search_filter());
        }
    });

    let s = state.clone();
    ui.on_open_channel(move |channel_name| {
        let name = channel_name.to_string();
        if name.trim().is_empty() {
            return;
        }
        let is_sub = s.db.is_subscribed(&name, &name);
        if let Some(app) = s.ui.upgrade() {
            app.set_player_open(false);
            app.set_channel_open(true);
            app.set_channel_loading(true);
            app.set_channel_subscribed(is_sub);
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
                let sub_now = sc.db.is_subscribed(&profile.id, &profile.name);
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
                        app.set_channel_subscribed(sub_now);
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

    let s = state.clone();
    ui.on_toggle_subscribe_channel(move || {
        if let Some(app) = s.ui.upgrade() {
            let ch = app.get_active_channel();
            let name = ch.name.to_string();
            if name.trim().is_empty() {
                return;
            }
            if let Ok(now_sub) = s
                .db
                .toggle_subscription(&ch.id.to_string(), &name, &ch.handle.to_string(), "")
            {
                app.set_channel_subscribed(now_sub);
                app.set_subscriptions_count(s.db.list_subscriptions().len() as i32);
                if now_sub && s.chime_enabled.load(Ordering::Relaxed) {
                    play_ui_chime(0);
                    show_celebration(s.rt.handle(), &s.ui, format!("Subscribed to {name}"));
                }
            }
        }
    });

    let s = state.clone();
    ui.on_toggle_subscribe_current_video(move || {
        if let Some(app) = s.ui.upgrade() {
            let ch_name = app.get_current_video().channel.to_string();
            if ch_name.trim().is_empty() {
                return;
            }
            if let Ok(now_sub) = s.db.toggle_subscription("", &ch_name, "", "") {
                app.set_current_video_subscribed(now_sub);
                app.set_subscriptions_count(s.db.list_subscriptions().len() as i32);
                if now_sub && s.chime_enabled.load(Ordering::Relaxed) {
                    play_ui_chime(0);
                }
                show_player_toast(
                    &s,
                    if now_sub {
                        format!("Subscribed to {ch_name}")
                    } else {
                        format!("Unsubscribed from {ch_name}")
                    },
                );
            }
        }
    });
}

fn bind_player_and_pip(ui: &AppWindow, pip: &PipWindow, state: &AppState) {
    let s = state.clone();
    ui.on_play_video(move |video_id| start_video_playback(s.clone(), video_id.to_string()));

    let s = state.clone();
    ui.on_close_player(move || {
        save_current_resume_position(&s);
        s.engine.send(PlayerCommand::Stop);
        s.active_video_id.lock().clear();
        if let Some(app) = s.ui.upgrade() {
            if app.get_is_fullscreen() {
                app.set_is_fullscreen(false);
                app.window().set_fullscreen(false);
            }
            app.set_player_open(false);
            app.set_is_playing(false);
            app.set_dock_folded(false);
            app.set_player_status(SharedString::default());
            app.set_active_caption_text(SharedString::default());
            app.set_up_next_countdown(0);
            app.set_up_next_title(SharedString::default());
        }
    });

    let s = state.clone();
    ui.on_toggle_play_pause(move || {
        save_current_resume_position(&s);
        s.engine.send(PlayerCommand::TogglePause);
    });

    let s = state.clone();
    ui.on_toggle_mute(move || {
        if let Some(app) = s.ui.upgrade() {
            let next = !app.get_is_muted();
            app.set_is_muted(next);
            s.engine.send(PlayerCommand::SetMuted(next));
        }
    });

    let s = state.clone();
    ui.on_set_volume(move |vol| {
        let clamped = vol.clamp(0.0, 1.0);
        if let Some(app) = s.ui.upgrade() {
            app.set_volume(clamped);
            if app.get_is_muted() && clamped > 0.01 {
                app.set_is_muted(false);
                s.engine.send(PlayerCommand::SetMuted(false));
            }
            save_theme_settings(&app, &s.db);
        }
        s.engine.send(PlayerCommand::SetVolume(clamped));
    });

    let s = state.clone();
    ui.on_cycle_speed(move || {
        let next_speed = {
            let mut idx = s.speed_idx.lock();
            *idx = (*idx + 1) % SPEED_STEPS.len();
            SPEED_STEPS[*idx]
        };
        let label = if (next_speed - 1.0).abs() < 0.01 {
            "1×".to_string()
        } else if (next_speed - 2.0).abs() < 0.01 {
            "2×".to_string()
        } else {
            format!("{next_speed}×")
        };
        if let Some(app) = s.ui.upgrade() {
            app.set_speed_label(SharedString::from(label.as_str()));
        }
        s.engine.send(PlayerCommand::SetSpeed(next_speed));
        show_player_toast(&s, format!("Playback speed: {label}"));
    });

    let s = state.clone();
    ui.on_boost_speed_start(move || {
        if s.speed_boost_active.swap(true, Ordering::AcqRel) {
            return;
        }
        let cur_idx = *s.speed_idx.lock();
        *s.pre_boost_speed_idx.lock() = cur_idx;
        s.engine.send(PlayerCommand::SetSpeed(2.0));
        if let Some(app) = s.ui.upgrade() {
            app.set_speed_boost_active(true);
            app.set_speed_label(SharedString::from("2×"));
        }
    });

    let s = state.clone();
    ui.on_boost_speed_end(move || {
        if !s.speed_boost_active.swap(false, Ordering::AcqRel) {
            return;
        }
        let prev_idx = (*s.pre_boost_speed_idx.lock()).min(SPEED_STEPS.len() - 1);
        *s.speed_idx.lock() = prev_idx;
        let prev_speed = SPEED_STEPS[prev_idx];
        let label = if (prev_speed - 1.0).abs() < 0.01 {
            "1×".to_string()
        } else if (prev_speed - 2.0).abs() < 0.01 {
            "2×".to_string()
        } else {
            format!("{prev_speed}×")
        };
        s.engine.send(PlayerCommand::SetSpeed(prev_speed));
        if let Some(app) = s.ui.upgrade() {
            app.set_speed_boost_active(false);
            app.set_speed_label(SharedString::from(label.as_str()));
        }
    });

    let s = state.clone();
    ui.on_dismiss_break(move |take_break| {
        s.continuous_watch_secs.store(0, Ordering::Relaxed);
        if let Some(app) = s.ui.upgrade() {
            app.set_break_overlay_open(false);
            if take_break {
                if app.get_is_fullscreen() {
                    app.set_is_fullscreen(false);
                    app.window().set_fullscreen(false);
                }
                app.set_player_open(false);
                app.set_dock_folded(false);
                show_celebration(
                    s.rt.handle(),
                    &s.ui,
                    "Enjoy your 5-minute mindful break!".to_string(),
                );
            } else if s.engine.snapshot().paused {
                s.engine.send(PlayerCommand::TogglePause);
            }
        }
    });

    let s = state.clone();
    ui.on_toggle_loop(move || {
        let next = !s.loop_enabled.load(Ordering::Relaxed);
        s.loop_enabled.store(next, Ordering::Relaxed);
        if let Some(app) = s.ui.upgrade() {
            app.set_loop_enabled(next);
        }
        show_player_toast(
            &s,
            if next {
                "Repeat video: On".to_string()
            } else {
                "Repeat video: Off".to_string()
            },
        );
    });

    let s = state.clone();
    ui.on_cycle_ab_loop(move || {
        let snap = s.engine.snapshot();
        let dur = snap.duration_secs.max(1.0);
        let cur = (snap.position_ms as f64 / 1000.0).clamp(0.0, dur);
        let (lbl, sr, er, toast) = {
            let mut ab = s.ab_loop.lock();
            match *ab {
                (None, _) => {
                    *ab = (Some(cur), None);
                    let m = (cur as u64) / 60;
                    let sec = (cur as u64) % 60;
                    (
                        "A→B",
                        (cur / dur) as f32,
                        -1.0f32,
                        format!("A–B Loop: Start A set at {m}:{sec:02}"),
                    )
                }
                (Some(a), None) => {
                    if cur > a + 0.5 {
                        *ab = (Some(a), Some(cur));
                        let am = (a as u64) / 60;
                        let as_ = (a as u64) % 60;
                        let bm = (cur as u64) / 60;
                        let bs = (cur as u64) % 60;
                        (
                            "A–B",
                            (a / dur) as f32,
                            (cur / dur) as f32,
                            format!("A–B Loop active: {am}:{as_:02} → {bm}:{bs:02}"),
                        )
                    } else {
                        *ab = (None, None);
                        ("A-B", -1.0f32, -1.0f32, "A–B Loop cleared".to_string())
                    }
                }
                (Some(_), Some(_)) => {
                    *ab = (None, None);
                    ("A-B", -1.0f32, -1.0f32, "A–B Loop cleared".to_string())
                }
            }
        };
        if let Some(app) = s.ui.upgrade() {
            app.set_ab_loop_label(SharedString::from(lbl));
            app.set_ab_start_ratio(sr);
            app.set_ab_end_ratio(er);
        }
        show_player_toast(&s, toast);
    });

    let s = state.clone();
    ui.on_cycle_eq_preset(move || {
        let next = ((s.eq_preset.load(Ordering::Relaxed) as i32) + 1) % 5;
        apply_eq_preset(&s, next);
    });

    let s = state.clone();
    ui.on_cycle_sleep_timer(move || {
        let next_mins = match *s.sleep_mode.lock() {
            SleepTimerMode::Off => 15,
            SleepTimerMode::Until(deadline) => {
                let rem_mins = deadline.saturating_duration_since(Instant::now()).as_secs() / 60;
                if rem_mins <= 15 {
                    30
                } else if rem_mins <= 30 {
                    60
                } else {
                    -1
                }
            }
            SleepTimerMode::EndOfVideo => 0,
        };
        apply_sleep_timer(&s, next_mins);
    });

    let s = state.clone();
    ui.on_toggle_captions(move || {
        if let Some(app) = s.ui.upgrade() {
            let next = !app.get_captions_enabled();
            app.set_captions_enabled(next);
            s.captions_enabled.store(next, Ordering::Relaxed);
            if !next {
                app.set_active_caption_text(SharedString::default());
            }
            save_theme_settings(&app, &s.db);
            show_player_toast(
                &s,
                if next {
                    "Captions: On".to_string()
                } else {
                    "Captions: Off".to_string()
                },
            );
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
    ui.on_toggle_fullscreen(move || {
        if let Some(app) = s.ui.upgrade() {
            let next = !app.get_is_fullscreen();
            app.set_is_fullscreen(next);
            app.window().set_fullscreen(next);
        }
    });

    let s = state.clone();
    ui.on_seek_relative(move |delta| s.engine.send(PlayerCommand::SeekDeltaSecs(delta as f64)));

    let s = state.clone();
    ui.on_seek_ratio(move |ratio| s.engine.send(PlayerCommand::SeekPercent(ratio)));

    let s = state.clone();
    ui.on_seek_to_secs(move |secs| s.engine.send(PlayerCommand::SeekToSecs(secs.max(0) as f64)));

    let s = state.clone();
    ui.on_scrub_hover(move |ratio| {
        let dur_secs = s.engine.snapshot().duration_secs.max(1.0);
        let hover_secs = (ratio.clamp(0.0, 1.0) as f64) * dur_secs;
        let chapter_title = {
            let chaps = s.active_chapters.lock();
            chaps
                .iter()
                .rev()
                .find(|c| hover_secs >= c.start_secs as f64)
                .map(|c| c.title.clone())
                .unwrap_or_default()
        };
        if let Some(app) = s.ui.upgrade() {
            app.set_hover_chapter_title(SharedString::from(chapter_title.as_str()));
        }
    });

    let s = state.clone();
    ui.on_toggle_like(move || apply_vote(&s, 1));

    let s = state.clone();
    ui.on_toggle_dislike(move || apply_vote(&s, -1));

    let s = state.clone();
    ui.on_add_to_queue(move |vid| {
        let id = vid.to_string();
        let meta = s.video_cache.lock().get(&id).cloned().unwrap_or(VideoMetadata {
            id: id.clone(),
            title: format!("Video {id}"),
            channel: String::new(),
            duration: String::new(),
            views: String::new(),
            published: String::new(),
            category: String::new(),
            thumbnail_url: String::new(),
            description: String::new(),
        });
        {
            let mut q = s.play_queue.lock();
            if !q.iter().any(|v| v.id == meta.id) {
                q.push(meta.clone());
            }
        }
        refresh_queue_ui(&s);
        show_player_toast(&s, format!("Queued: {}", meta.title));
        spawn_prefetch_next(s.clone());
    });

    let s = state.clone();
    ui.on_remove_from_queue(move |idx| {
        let i = idx.max(0) as usize;
        {
            let mut q = s.play_queue.lock();
            if i < q.len() {
                q.remove(i);
            }
        }
        refresh_queue_ui(&s);
    });

    let s = state.clone();
    ui.on_move_queue_item(move |idx, delta| {
        let i = idx.max(0) as usize;
        let target = idx + delta;
        if target < 0 {
            return;
        }
        let t = target as usize;
        {
            let mut q = s.play_queue.lock();
            if i < q.len() && t < q.len() && i != t {
                q.swap(i, t);
            }
        }
        refresh_queue_ui(&s);
    });

    let s = state.clone();
    ui.on_clear_queue(move || {
        s.play_queue.lock().clear();
        refresh_queue_ui(&s);
    });

    let s = state.clone();
    ui.on_play_next_in_queue(move || {
        if let Some(app) = s.ui.upgrade() {
            app.set_up_next_countdown(0);
            app.set_up_next_title(SharedString::default());
        }
        play_next_video(s.clone());
    });

    let s = state.clone();
    ui.on_cancel_up_next(move || {
        s.up_next_canceled.store(true, Ordering::Relaxed);
        if let Some(app) = s.ui.upgrade() {
            app.set_up_next_countdown(0);
            app.set_up_next_title(SharedString::default());
        }
    });

    let s = state.clone();
    ui.on_select_quality(move |itag| {
        let Some(app) = s.ui.upgrade() else { return };
        let vid = app.get_current_video().id.to_string();
        let manifest_opt = s.manifest_cache.lock().get(&vid).cloned();
        let Some(manifest) = manifest_opt else { return };
        let Some(fmt) = manifest.formats.iter().find(|f| f.itag == itag as u32) else { return };
        let Some(url) = fmt.url.clone() else { return };

        let cur_pos_secs = s.engine.snapshot().position_ms as f64 / 1000.0;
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
            start_secs: (cur_pos_secs >= 3.0).then_some(cur_pos_secs),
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

        let cur_pos_secs = s.engine.snapshot().position_ms as f64 / 1000.0;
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
            start_secs: (cur_pos_secs >= 3.0).then_some(cur_pos_secs),
        });
    });

    // Always-on-top Picture-in-Picture window
    let s = state.clone();
    ui.on_open_pip(move || {
        if let (Some(app), Some(pip_win)) = (s.ui.upgrade(), s.pip.upgrade()) {
            if app.get_is_fullscreen() {
                app.set_is_fullscreen(false);
                app.window().set_fullscreen(false);
            }
            pip_win.set_video_frame(app.get_video_frame());
            pip_win.set_video_title(app.get_current_video().title);
            pip_win.set_is_playing(app.get_is_playing());
            pip_win.set_progress(app.get_playback_progress());
            app.set_player_open(false);
            app.set_dock_folded(false);
            s.pip_open.store(true, Ordering::Relaxed);
            let _ = pip_win.show();
        }
    });

    let s = state.clone();
    pip.on_toggle_play(move || s.engine.send(PlayerCommand::TogglePause));

    let s = state.clone();
    pip.on_prev_track(move || {
        s.engine.send(PlayerCommand::SeekToSecs(0.0));
    });

    let s = state.clone();
    pip.on_next_track(move || {
        play_next_video(s.clone());
    });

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
        save_current_resume_position(&s);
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

    // Native jitter-free PiP window dragging (uses physical Win32 cursor coords so there is zero DPI or feedback-loop jitter)
    let pip_drag_offset: Arc<Mutex<Option<(i32, i32)>>> = Arc::new(Mutex::new(None));

    let s = state.clone();
    let drag_start_offset = pip_drag_offset.clone();
    pip.on_drag_start(move || {
        if let Some(pip_win) = s.pip.upgrade() {
            #[cfg(target_os = "windows")]
            if let Some((cx, cy)) = cursor_screen_pos() {
                let pos = pip_win.window().position();
                *drag_start_offset.lock() = Some((pos.x - cx, pos.y - cy));
            }
            #[cfg(not(target_os = "windows"))]
            {
                let _ = (&pip_win, &drag_start_offset);
            }
        }
    });

    let s = state.clone();
    let drag_move_offset = pip_drag_offset.clone();
    pip.on_drag_move(move |dx, dy| {
        if let Some(pip_win) = s.pip.upgrade() {
            #[cfg(target_os = "windows")]
            {
                let _ = (dx, dy);
                if let (Some((ox, oy)), Some((cx, cy))) =
                    (*drag_move_offset.lock(), cursor_screen_pos())
                {
                    pip_win
                        .window()
                        .set_position(PhysicalPosition::new(cx + ox, cy + oy));
                }
            }
            #[cfg(not(target_os = "windows"))]
            {
                let _ = &drag_move_offset;
                let scale = pip_win.window().scale_factor().max(1.0);
                let pos = pip_win.window().position();
                pip_win.window().set_position(PhysicalPosition::new(
                    pos.x + (dx * scale).round() as i32,
                    pos.y + (dy * scale).round() as i32,
                ));
            }
        }
    });

    // Corner-Snap on drag release when near screen edges
    let s = state.clone();
    let drag_end_offset = pip_drag_offset.clone();
    pip.on_drag_end(move || {
        *drag_end_offset.lock() = None;
        #[cfg(target_os = "windows")]
        if let Some(pip_win) = s.pip.upgrade() {
            if let Some((sw, sh)) = primary_screen_size() {
                let pos = pip_win.window().position();
                let sz = pip_win.window().size();
                let w = sz.width as i32;
                let h = sz.height as i32;
                let margin = 16;
                let bottom_margin = 60;
                let snap_dist = 48;

                let mut nx = pos.x;
                let mut ny = pos.y;
                if nx < margin + snap_dist {
                    nx = margin;
                } else if nx + w > sw - margin - snap_dist {
                    nx = (sw - w - margin).max(margin);
                }
                if ny < margin + snap_dist {
                    ny = margin;
                } else if ny + h > sh - bottom_margin - snap_dist {
                    ny = (sh - h - bottom_margin).max(margin);
                }
                if nx != pos.x || ny != pos.y {
                    pip_win.window().set_position(PhysicalPosition::new(nx, ny));
                }
            }
        }
        #[cfg(not(target_os = "windows"))]
        let _ = &s;
    });

    // Cycle PiP window size: M (420×236) -> L (560×315) -> S (320×180)
    let pip_size_idx = Arc::new(Mutex::new(1usize));
    let s = state.clone();
    pip.on_cycle_size(move || {
        const SIZES: [(&str, f32, f32); 3] = [
            ("S", 320.0, 180.0),
            ("M", 420.0, 236.0),
            ("L", 560.0, 315.0),
        ];
        let next = {
            let mut idx = pip_size_idx.lock();
            *idx = (*idx + 1) % SIZES.len();
            *idx
        };
        let (label, w, h) = SIZES[next];
        if let Some(pip_win) = s.pip.upgrade() {
            pip_win.set_size_label(SharedString::from(label));
            pip_win.window().set_size(LogicalSize::new(w, h));
        }
    });
}

#[cfg(target_os = "windows")]
fn cursor_screen_pos() -> Option<(i32, i32)> {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
    let mut pt = POINT::default();
    unsafe { GetCursorPos(&mut pt).ok()? };
    Some((pt.x, pt.y))
}

#[cfg(target_os = "windows")]
fn primary_screen_size() -> Option<(i32, i32)> {
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};
    let (w, h) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    (w > 320 && h > 240).then_some((w, h))
}

fn read_clipboard_text() -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::Foundation::{HGLOBAL, HWND};
        use windows::Win32::System::DataExchange::{
            CloseClipboard, GetClipboardData, OpenClipboard,
        };
        use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};

        const CF_UNICODETEXT: u32 = 13;
        unsafe {
            OpenClipboard(HWND::default()).ok()?;
            let result = (|| -> Option<String> {
                let handle = GetClipboardData(CF_UNICODETEXT).ok()?;
                let hglobal = HGLOBAL(handle.0);
                let ptr = GlobalLock(hglobal) as *const u16;
                if ptr.is_null() {
                    return None;
                }
                let mut len = 0usize;
                while len < 4096 && *ptr.add(len) != 0 {
                    len += 1;
                }
                let slice = std::slice::from_raw_parts(ptr, len);
                let text = String::from_utf16_lossy(slice);
                let _ = GlobalUnlock(hglobal);
                Some(text)
            })();
            let _ = CloseClipboard();
            result
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}

fn is_valid_yt_id(s: &str) -> bool {
    s.len() == 11
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn extract_youtube_video_id(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if is_valid_yt_id(trimmed) {
        return Some(trimmed.to_string());
    }
    for token in trimmed.split_whitespace() {
        let cleaned = token.trim_matches(|c: char| matches!(c, '<' | '>' | '"' | '\'' | '(' | ')'));
        if let Some(pos) = cleaned.find("v=") {
            let cand: String = cleaned[pos + 2..]
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                .collect();
            if is_valid_yt_id(&cand) {
                return Some(cand);
            }
        }
        for marker in ["youtu.be/", "/shorts/", "/embed/", "/live/"] {
            if let Some(pos) = cleaned.find(marker) {
                let rest = &cleaned[pos + marker.len()..];
                let cand: String = rest
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                    .collect();
                if is_valid_yt_id(&cand) {
                    return Some(cand);
                }
            }
        }
    }
    None
}

fn apply_eq_preset(s: &AppState, idx: i32) {
    let clamped = idx.clamp(0, 4);
    s.eq_preset.store(clamped as u8, Ordering::Relaxed);
    s.engine.send(PlayerCommand::SetEqPreset(clamped as u8));
    if let Some(app) = s.ui.upgrade() {
        app.set_eq_preset(clamped);
        app.set_eq_preset_label(SharedString::from(EQ_SHORT_LABELS[clamped as usize]));
        save_theme_settings(&app, &s.db);
    }
    show_player_toast(&s, format!("Audio EQ: {}", EQ_FULL_NAMES[clamped as usize]));
}

fn apply_sleep_timer(s: &AppState, mins: i32) {
    let (mode, label, toast) = if mins < 0 {
        (
            SleepTimerMode::EndOfVideo,
            "End of Video".to_string(),
            "Sleep timer: Pause at end of video".to_string(),
        )
    } else if mins == 0 {
        (
            SleepTimerMode::Off,
            String::new(),
            "Sleep timer: Off".to_string(),
        )
    } else {
        let secs = (mins as u64) * 60;
        (
            SleepTimerMode::Until(Instant::now() + Duration::from_secs(secs)),
            format!("{mins}:00"),
            format!("Sleep timer set for {mins} min"),
        )
    };
    *s.sleep_mode.lock() = mode;
    if let Some(app) = s.ui.upgrade() {
        app.set_sleep_timer_label(SharedString::from(label.as_str()));
    }
    show_player_toast(s, toast);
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

    ui.on_open_download_in_folder(move |path| {
        open_in_explorer(&path.to_string());
    });

    let s = state.clone();
    ui.on_open_downloads_folder(move || {
        let dir = s
            .ui
            .upgrade()
            .map(|a| a.get_download_dir().to_string())
            .filter(|p| !p.trim().is_empty())
            .unwrap_or_else(default_download_dir);
        let _ = std::fs::create_dir_all(&dir);
        open_in_explorer(&dir);
    });

    let s = state.clone();
    ui.on_set_download_dir(move |path| {
        let trimmed = path.trim();
        let resolved = if trimmed.is_empty() {
            default_download_dir()
        } else {
            trimmed.to_string()
        };
        let _ = std::fs::create_dir_all(&resolved);
        if let Some(app) = s.ui.upgrade() {
            app.set_download_dir(SharedString::from(resolved.as_str()));
            save_theme_settings(&app, &s.db);
            app.set_settings_status(SharedString::from(format!(
                "Download folder saved: {resolved}"
            )));
        }
    });

    let s = state.clone();
    ui.on_pick_download_preset(move |idx| {
        let base = match idx {
            1 => dirs::download_dir(),
            2 => dirs::audio_dir(),
            _ => dirs::video_dir(),
        }
        .or_else(dirs::download_dir)
        .unwrap_or_else(|| PathBuf::from("."));
        let full = base.join("WinTube").to_string_lossy().to_string();
        let _ = std::fs::create_dir_all(&full);
        if let Some(app) = s.ui.upgrade() {
            app.set_download_dir(SharedString::from(full.as_str()));
            save_theme_settings(&app, &s.db);
            app.set_settings_status(SharedString::from(format!(
                "Download folder set to: {full}"
            )));
        }
    });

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
            if let Some((first, rest)) = items.split_first() {
                // Enqueue the rest of the playlist into active Play Queue!
                {
                    let cache = s.video_cache.lock();
                    let mut q = s.play_queue.lock();
                    q.clear();
                    for vid in rest {
                        let meta = cache.get(vid).cloned().unwrap_or(VideoMetadata {
                            id: vid.clone(),
                            title: format!("Playlist Video ({vid})"),
                            channel: String::new(),
                            duration: String::new(),
                            views: String::new(),
                            published: String::new(),
                            category: String::new(),
                            thumbnail_url: String::new(),
                            description: String::new(),
                        });
                        q.push(meta);
                    }
                }
                refresh_queue_ui(&s);
                if let Some(app) = s.ui.upgrade() {
                    app.invoke_play_video(SharedString::from(first.as_str()));
                }
            }
        }
    });

    // Batch Playlist Downloader (Video 1080p or Audio-Only M4A)
    let s = state.clone();
    ui.on_download_playlist(move |playlist_id, audio_only| {
        if let Ok(items) = s.db.list_playlist_videos(&playlist_id.to_string()) {
            let quality = if audio_only { "Audio" } else { "1080p" };
            for vid in items {
                let meta = s.video_cache.lock().get(&vid).cloned();
                s.downloads.enqueue(vid, meta, quality.to_string());
            }
            if let Some(app) = s.ui.upgrade() {
                app.set_active_tab(3); // Jump straight to Downloads tab to monitor batch progress
            }
        }
    });

    // Settings Toggles
    let s = state.clone();
    ui.on_toggle_ambient_mode(move || {
        if let Some(app) = s.ui.upgrade() {
            let next = !app.get_ambient_mode();
            app.set_ambient_mode(next);
            save_theme_settings(&app, &s.db);
        }
    });

    let s = state.clone();
    ui.on_toggle_sponsorblock(move || {
        if let Some(app) = s.ui.upgrade() {
            let next = !app.get_sponsorblock_enabled();
            app.set_sponsorblock_enabled(next);
            s.sponsorblock_enabled.store(next, Ordering::Relaxed);
            save_theme_settings(&app, &s.db);
        }
    });

    let s = state.clone();
    ui.on_toggle_sb_category(move |idx| {
        if let Some(app) = s.ui.upgrade() {
            let i = idx.clamp(0, 4) as usize;
            let next = {
                let mut cats = s.sb_cats.lock();
                cats[i] = !cats[i];
                cats[i]
            };
            match i {
                0 => app.set_sb_sponsor(next),
                1 => app.set_sb_intro(next),
                2 => app.set_sb_outro(next),
                3 => app.set_sb_selfpromo(next),
                _ => app.set_sb_interaction(next),
            }
            save_theme_settings(&app, &s.db);
        }
    });

    let s = state.clone();
    ui.on_toggle_dearrow(move || {
        if let Some(app) = s.ui.upgrade() {
            let next = !app.get_dearrow_enabled();
            app.set_dearrow_enabled(next);
            s.dearrow_enabled.store(next, Ordering::Relaxed);
            save_theme_settings(&app, &s.db);
        }
    });

    let s = state.clone();
    ui.on_set_eq_preset(move |idx| {
        apply_eq_preset(&s, idx);
    });

    let s = state.clone();
    ui.on_toggle_loudness_norm(move || {
        if let Some(app) = s.ui.upgrade() {
            let next = !app.get_loudness_norm();
            app.set_loudness_norm(next);
            s.loudness_norm.store(next, Ordering::Relaxed);
            s.engine.send(PlayerCommand::SetLoudnessNorm(next));
            save_theme_settings(&app, &s.db);
            show_player_toast(
                &s,
                if next {
                    "Loudness Normalization: On".to_string()
                } else {
                    "Loudness Normalization: Off".to_string()
                },
            );
        }
    });

    let s = state.clone();
    ui.on_set_sleep_timer(move |mins| {
        apply_sleep_timer(&s, mins);
    });

    let s = state.clone();
    ui.on_toggle_resume_playback(move || {
        if let Some(app) = s.ui.upgrade() {
            let next = !app.get_resume_playback();
            app.set_resume_playback(next);
            s.resume_playback.store(next, Ordering::Relaxed);
            save_theme_settings(&app, &s.db);
        }
    });

    let s = state.clone();
    ui.on_toggle_autoplay_up_next(move || {
        if let Some(app) = s.ui.upgrade() {
            let next = !app.get_autoplay_up_next();
            app.set_autoplay_up_next(next);
            s.autoplay_up_next.store(next, Ordering::Relaxed);
            save_theme_settings(&app, &s.db);
        }
    });

    let s = state.clone();
    ui.on_set_caption_font_size(move |sz| {
        if let Some(app) = s.ui.upgrade() {
            app.set_caption_font_size(sz.clamp(14, 24));
            save_theme_settings(&app, &s.db);
        }
    });

    let s = state.clone();
    ui.on_toggle_minimize_to_tray(move || {
        if let Some(app) = s.ui.upgrade() {
            let next = !app.get_minimize_to_tray();
            app.set_minimize_to_tray(next);
            s.minimize_to_tray.store(next, Ordering::Relaxed);
            save_theme_settings(&app, &s.db);
        }
    });

    let s = state.clone();
    ui.on_toggle_history_enabled(move || {
        if let Some(app) = s.ui.upgrade() {
            let next = !app.get_history_enabled();
            app.set_history_enabled(next);
            s.history_enabled.store(next, Ordering::Relaxed);
            save_theme_settings(&app, &s.db);
        }
    });

    let s = state.clone();
    ui.on_set_break_interval(move |mins| {
        let clamped = if matches!(mins, 0 | 30 | 45 | 60) { mins } else { 45 };
        s.break_interval_mins.store(clamped, Ordering::Relaxed);
        s.continuous_watch_secs.store(0, Ordering::Relaxed);
        if let Some(app) = s.ui.upgrade() {
            app.set_break_interval_mins(clamped);
            save_theme_settings(&app, &s.db);
            app.set_settings_status(SharedString::from(if clamped == 0 {
                "Session break reminders turned off.".to_string()
            } else {
                format!("Session break reminder set to every {clamped} min.")
            }));
        }
    });

    let s = state.clone();
    ui.on_toggle_night_care(move || {
        if let Some(app) = s.ui.upgrade() {
            let next = !app.get_night_care_enabled();
            app.set_night_care_enabled(next);
            s.night_care_enabled.store(next, Ordering::Relaxed);
            update_night_care_theme(&app, next);
            save_theme_settings(&app, &s.db);
        }
    });

    let s = state.clone();
    ui.on_toggle_chime_enabled(move || {
        if let Some(app) = s.ui.upgrade() {
            let next = !app.get_chime_enabled();
            app.set_chime_enabled(next);
            s.chime_enabled.store(next, Ordering::Relaxed);
            save_theme_settings(&app, &s.db);
            if next {
                play_ui_chime(0);
            }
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
    ui.on_dock_size_changed(move |w, h| {
        if let Some(app) = s.ui.upgrade() {
            app.set_dock_width(w.clamp(440, 960));
            app.set_dock_height(h.clamp(44, 84));
            save_theme_settings(&app, &s.db);
        }
    });

    let s = state.clone();
    ui.on_clear_all_history(move || {
        let _ = s.db.clear_watch_history();
        let _ = s.db.clear_search_history();
        let _ = s.db.clear_all_resume_positions();
        if let Some(app) = s.ui.upgrade() {
            app.set_watched_count(0);
            refresh_search_history_ui(&app, &s.db);
            app.set_settings_status(SharedString::from(
                "Watch history, search history, and resume timestamps cleared.",
            ));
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
        s.manifest_timestamps.lock().clear();
        s.client.clear_disk_thumbnail_cache();
        if let Some(app) = s.ui.upgrade() {
            app.set_is_loading(true);
            app.set_settings_status(SharedString::from(
                "Metadata, stream manifest, and disk thumbnail caches cleared.",
            ));
        }
        spawn_topic_feed(s.clone(), 0);
    });

    let s = state.clone();
    ui.on_export_library_backup(move || {
        let backup_path = Database::default_backup_path();
        match s.db.export_backup_to(&backup_path) {
            Ok(()) => {
                let p_str = backup_path.to_string_lossy().to_string();
                open_in_explorer(&p_str);
                if let Some(app) = s.ui.upgrade() {
                    app.set_settings_status(SharedString::from(format!(
                        "Backup exported to {p_str}"
                    )));
                }
            }
            Err(err) => {
                if let Some(app) = s.ui.upgrade() {
                    app.set_settings_status(SharedString::from(format!(
                        "Backup export failed: {err}"
                    )));
                }
            }
        }
    });

    let s = state.clone();
    ui.on_import_library_backup(move || {
        let backup_path = Database::default_backup_path();
        match s.db.import_backup_from(&backup_path) {
            Ok((pl_count, sub_count)) => {
                let loaded = ThemeSettings::load(&s.db).unwrap_or_default();
                let eq_idx = loaded.eq_preset.clamp(0, 4);
                s.sponsorblock_enabled
                    .store(loaded.sponsorblock_enabled, Ordering::Relaxed);
                *s.sb_cats.lock() = [
                    loaded.sb_sponsor,
                    loaded.sb_intro,
                    loaded.sb_outro,
                    loaded.sb_selfpromo,
                    loaded.sb_interaction,
                ];
                s.dearrow_enabled
                    .store(loaded.dearrow_enabled, Ordering::Relaxed);
                s.eq_preset.store(eq_idx as u8, Ordering::Relaxed);
                s.loudness_norm
                    .store(loaded.loudness_norm, Ordering::Relaxed);
                s.resume_playback
                    .store(loaded.resume_playback, Ordering::Relaxed);
                s.autoplay_up_next
                    .store(loaded.autoplay_up_next, Ordering::Relaxed);
                s.captions_enabled
                    .store(loaded.captions_enabled, Ordering::Relaxed);
                s.minimize_to_tray
                    .store(loaded.minimize_to_tray, Ordering::Relaxed);
                s.history_enabled
                    .store(loaded.history_enabled, Ordering::Relaxed);
                s.focus_mode.store(loaded.focus_mode, Ordering::Relaxed);
                s.break_interval_mins
                    .store(loaded.break_interval_mins, Ordering::Relaxed);
                s.night_care_enabled
                    .store(loaded.night_care_enabled, Ordering::Relaxed);
                s.chime_enabled
                    .store(loaded.chime_enabled, Ordering::Relaxed);
                s.engine.send(PlayerCommand::SetVolume(loaded.volume));
                s.engine.send(PlayerCommand::SetEqPreset(eq_idx as u8));
                s.engine
                    .send(PlayerCommand::SetLoudnessNorm(loaded.loudness_norm));

                if let Some(app) = s.ui.upgrade() {
                    app.global::<Theme>().set_preset_index(loaded.preset_index);
                    app.global::<Theme>()
                        .set_vibrancy_mode(SharedString::from(loaded.vibrancy_mode.as_str()));
                    apply_windows_glass(&app, &loaded.vibrancy_mode);
                    app.set_ambient_mode(loaded.ambient_mode);
                    app.set_sponsorblock_enabled(loaded.sponsorblock_enabled);
                    app.set_sb_sponsor(loaded.sb_sponsor);
                    app.set_sb_intro(loaded.sb_intro);
                    app.set_sb_outro(loaded.sb_outro);
                    app.set_sb_selfpromo(loaded.sb_selfpromo);
                    app.set_sb_interaction(loaded.sb_interaction);
                    app.set_dearrow_enabled(loaded.dearrow_enabled);
                    app.set_eq_preset(eq_idx);
                    app.set_eq_preset_label(SharedString::from(EQ_SHORT_LABELS[eq_idx as usize]));
                    app.set_loudness_norm(loaded.loudness_norm);
                    app.set_download_dir(SharedString::from(loaded.download_dir.as_str()));
                    app.set_resume_playback(loaded.resume_playback);
                    app.set_autoplay_up_next(loaded.autoplay_up_next);
                    app.set_captions_enabled(loaded.captions_enabled);
                    app.set_caption_font_size(loaded.caption_font_size.clamp(14, 24));
                    app.set_minimize_to_tray(loaded.minimize_to_tray);
                    app.set_history_enabled(loaded.history_enabled);
                    app.set_focus_mode(loaded.focus_mode);
                    app.set_break_interval_mins(loaded.break_interval_mins);
                    app.set_night_care_enabled(loaded.night_care_enabled);
                    app.set_chime_enabled(loaded.chime_enabled);
                    update_night_care_theme(&app, loaded.night_care_enabled);
                    sync_wellbeing_ui(&app, &s.db);
                    app.set_volume(loaded.volume.clamp(0.0, 1.0));
                    app.set_dock_width(loaded.dock_width.clamp(440, 960));
                    app.set_dock_height(loaded.dock_height.clamp(44, 84));
                    app.set_watched_count(s.db.watch_history_count().unwrap_or(0) as i32);
                    app.set_subscriptions_count(sub_count as i32);
                    refresh_playlists_ui(&app, &s.db);
                    refresh_downloads_ui(&app, &s.db);
                    refresh_search_history_ui(&app, &s.db);
                    app.set_settings_status(SharedString::from(format!(
                        "Backup restored: {pl_count} playlists & {sub_count} subscriptions."
                    )));
                }
            }
            Err(_) => {
                if let Some(app) = s.ui.upgrade() {
                    app.set_settings_status(SharedString::from(format!(
                        "No backup found at {}. Click Export JSON first.",
                        backup_path.display()
                    )));
                }
            }
        }
    });

    let s = state.clone();
    ui.on_reset_all_settings(move || {
        let def = ThemeSettings::default();
        let _ = def.save(&s.db);

        s.sponsorblock_enabled
            .store(def.sponsorblock_enabled, Ordering::Relaxed);
        *s.sb_cats.lock() = [
            def.sb_sponsor,
            def.sb_intro,
            def.sb_outro,
            def.sb_selfpromo,
            def.sb_interaction,
        ];
        s.dearrow_enabled
            .store(def.dearrow_enabled, Ordering::Relaxed);
        s.eq_preset.store(def.eq_preset as u8, Ordering::Relaxed);
        s.loudness_norm.store(def.loudness_norm, Ordering::Relaxed);
        s.loop_enabled.store(false, Ordering::Relaxed);
        *s.ab_loop.lock() = (None, None);
        *s.sleep_mode.lock() = SleepTimerMode::Off;
        s.resume_playback
            .store(def.resume_playback, Ordering::Relaxed);
        s.autoplay_up_next
            .store(def.autoplay_up_next, Ordering::Relaxed);
        s.captions_enabled
            .store(def.captions_enabled, Ordering::Relaxed);
        s.minimize_to_tray
            .store(def.minimize_to_tray, Ordering::Relaxed);
        s.history_enabled
            .store(def.history_enabled, Ordering::Relaxed);
        s.focus_mode.store(def.focus_mode, Ordering::Relaxed);
        s.break_interval_mins
            .store(def.break_interval_mins, Ordering::Relaxed);
        s.night_care_enabled
            .store(def.night_care_enabled, Ordering::Relaxed);
        s.chime_enabled.store(def.chime_enabled, Ordering::Relaxed);
        s.speed_boost_active.store(false, Ordering::Relaxed);
        *s.speed_idx.lock() = 2; // 1.0x

        s.engine.send(PlayerCommand::SetVolume(def.volume));
        s.engine.send(PlayerCommand::SetSpeed(1.0));
        s.engine.send(PlayerCommand::SetEqPreset(0));
        s.engine.send(PlayerCommand::SetLoudnessNorm(false));

        if let Some(app) = s.ui.upgrade() {
            app.global::<Theme>().set_preset_index(def.preset_index);
            app.global::<Theme>()
                .set_vibrancy_mode(SharedString::from(def.vibrancy_mode.as_str()));
            apply_windows_glass(&app, &def.vibrancy_mode);
            app.set_ambient_mode(def.ambient_mode);
            app.set_sponsorblock_enabled(def.sponsorblock_enabled);
            app.set_sb_sponsor(def.sb_sponsor);
            app.set_sb_intro(def.sb_intro);
            app.set_sb_outro(def.sb_outro);
            app.set_sb_selfpromo(def.sb_selfpromo);
            app.set_sb_interaction(def.sb_interaction);
            app.set_dearrow_enabled(def.dearrow_enabled);
            app.set_eq_preset(def.eq_preset);
            app.set_eq_preset_label(SharedString::from("Flat"));
            app.set_loudness_norm(def.loudness_norm);
            app.set_loop_enabled(false);
            app.set_ab_loop_label(SharedString::from("A-B"));
            app.set_ab_start_ratio(-1.0);
            app.set_ab_end_ratio(-1.0);
            app.set_sleep_timer_label(SharedString::default());
            app.set_download_dir(SharedString::from(def.download_dir.as_str()));
            app.set_resume_playback(def.resume_playback);
            app.set_autoplay_up_next(def.autoplay_up_next);
            app.set_captions_enabled(def.captions_enabled);
            app.set_caption_font_size(def.caption_font_size);
            app.set_minimize_to_tray(def.minimize_to_tray);
            app.set_history_enabled(def.history_enabled);
            app.set_focus_mode(def.focus_mode);
            app.set_break_interval_mins(def.break_interval_mins);
            app.set_night_care_enabled(def.night_care_enabled);
            app.set_chime_enabled(def.chime_enabled);
            app.set_speed_boost_active(false);
            update_night_care_theme(&app, def.night_care_enabled);
            app.set_volume(def.volume);
            app.set_speed_label(SharedString::from("1×"));
            app.set_dock_width(def.dock_width);
            app.set_dock_height(def.dock_height);
            app.set_settings_status(SharedString::from(
                "All settings restored to factory defaults.",
            ));
        }
    });
}

fn start_video_playback(s: AppState, vid: String) {
    save_current_resume_position(&s);
    *s.active_video_id.lock() = vid.clone();
    s.active_sponsors.lock().clear();
    s.skipped_sponsors.lock().clear();
    s.active_captions.lock().clear();
    s.active_chapters.lock().clear();
    s.active_related.lock().clear();
    *s.ab_loop.lock() = (None, None);
    s.up_next_canceled.store(false, Ordering::Relaxed);
    s.speed_boost_active.store(false, Ordering::Relaxed);

    let session_vids = s.session_videos_watched.fetch_add(1, Ordering::Relaxed) + 1;
    let (streak_now, streak_bumped) = s
        .db
        .record_daily_activity()
        .unwrap_or_else(|_| (s.db.wellbeing_stats(), false));

    if let Some(app) = s.ui.upgrade() {
        app.set_session_videos_watched(session_vids as i32);
        app.set_streak_days(streak_now.watch_streak_days as i32);
        app.set_speed_boost_active(false);
        app.set_break_overlay_open(false);
        if streak_bumped && streak_now.watch_streak_days > 1 {
            show_celebration(
                s.rt.handle(),
                &s.ui,
                format!("{} Day Curiosity Streak!", streak_now.watch_streak_days),
            );
        }
        if let Some(meta) = s.video_cache.lock().get(&vid).cloned() {
            app.set_current_video(to_video_card(&meta, Image::default(), false));
            app.set_duration_text(SharedString::from(meta.duration.as_str()));
            app.set_current_video_subscribed(s.db.is_subscribed("", &meta.channel));
        }
        app.set_audio_only(false);
        app.set_video_frame(Image::default());
        app.set_video_description(SharedString::default());
        app.set_playback_progress(0.0);
        app.set_duration_secs(0);
        app.set_current_time_text(SharedString::from("0:00"));
        app.set_active_chapter_title(SharedString::default());
        app.set_hover_chapter_title(SharedString::default());
        app.set_active_caption_text(SharedString::default());
        app.set_ab_loop_label(SharedString::from("A-B"));
        app.set_ab_start_ratio(-1.0);
        app.set_ab_end_ratio(-1.0);
        app.set_up_next_countdown(0);
        app.set_up_next_title(SharedString::default());
        app.set_selected_itag(0);
        app.set_sponsor_segments(ModelRc::from(Rc::new(VecModel::from(Vec::new()))));
        app.set_video_chapters(ModelRc::from(Rc::new(VecModel::from(Vec::new()))));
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

        // 2. Resolve live YouTube stream via InnerTube (reuse fresh prefetched manifest if < 12 min old)
        let cached_manifest = {
            let is_fresh = s
                .manifest_timestamps
                .lock()
                .get(&vid)
                .map(|t| t.elapsed() < Duration::from_secs(720))
                .unwrap_or(false);
            if is_fresh {
                s.manifest_cache.lock().get(&vid).cloned()
            } else {
                None
            }
        };

        let manifest = if let Some(m) = cached_manifest {
            m
        } else {
            match s.client.fetch_player(&vid).await {
                Ok(m) => {
                    s.manifest_timestamps
                        .lock()
                        .insert(vid.clone(), Instant::now());
                    m
                }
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
            }
        };

        // Prefer 720p adaptive H.264 MP4 + Original AAC audio for hardware decode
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

        let mut meta = s
            .video_cache
            .lock()
            .get(&vid)
            .cloned()
            .unwrap_or_else(|| manifest.metadata.clone());
        if meta.description.is_empty() {
            meta.description = manifest.metadata.description.clone();
        }
        if meta.duration.is_empty() {
            meta.duration = manifest.metadata.duration.clone();
        }
        if meta.channel.is_empty() {
            meta.channel = manifest.metadata.channel.clone();
        }
        if meta.title.is_empty() {
            meta.title = manifest.metadata.title.clone();
        }

        if s.history_enabled.load(Ordering::Relaxed) {
            let _ = s.db.record_watch(
                &meta.id,
                &meta.title,
                &meta.channel,
                &meta.duration,
                &meta.thumbnail_url,
            );
        }

        let dur_secs_u64 = parse_duration_to_secs(&meta.duration).max(1);
        let dur_secs = dur_secs_u64 as f64;
        let chapters = parse_description_chapters(&meta.description, dur_secs_u64);
        *s.active_chapters.lock() = chapters.clone();

        // Resume Where You Left Off
        let resume_secs: Option<f64> = if s.resume_playback.load(Ordering::Relaxed) {
            s.db.get_resume_position(&vid)
                .map(|sec| sec as f64)
                .filter(|&sec| sec >= 5.0 && (dur_secs <= 15.0 || sec < dur_secs * 0.94))
        } else {
            None
        };
        if let Some(sec) = resume_secs {
            let m = (sec as u64) / 60;
            let rem = (sec as u64) % 60;
            show_player_toast(&s, format!("Resumed at {m}:{rem:02}"));
        }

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
                start_secs: resume_secs,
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

        let ui_chapters = map_chapters(&chapters, dur_secs);
        let is_sub = s.db.is_subscribed("", &meta.channel);
        let description_text = meta.description.clone();

        let thumb_buf = s.client.fetch_image(&meta.thumbnail_url).await;
        let watched = s.db.watch_history_count().unwrap_or(0) as i32;
        let ui_c = s.ui.clone();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(app) = ui_c.upgrade() {
                app.set_current_video(to_video_card(&meta, buf_to_image(thumb_buf), false));
                app.set_video_description(SharedString::from(description_text.as_str()));
                app.set_current_video_subscribed(is_sub);
                app.set_duration_secs(dur_secs.round() as i32);
                app.set_video_chapters(ModelRc::from(Rc::new(VecModel::from(ui_chapters))));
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

        // 3. Concurrently load SponsorBlock segments (using user's selected categories)
        let s_sb = s.clone();
        let vid_sb = vid.clone();
        tokio::spawn(async move {
            let flags = *s_sb.sb_cats.lock();
            const ALL_CATS: [&str; 5] = ["sponsor", "intro", "outro", "selfpromo", "interaction"];
            let cats: Vec<&str> = ALL_CATS
                .iter()
                .enumerate()
                .filter_map(|(i, c)| flags[i].then_some(*c))
                .collect();
            let segs = s_sb
                .client
                .fetch_sponsorblock_segments(&vid_sb, &cats)
                .await;
            if segs.is_empty() {
                return;
            }
            if *s_sb.active_video_id.lock() != vid_sb {
                return;
            }
            *s_sb.active_sponsors.lock() = segs.clone();
            let d = s_sb.engine.snapshot().duration_secs.max(dur_secs);
            let ui_segs = map_sponsor_segments(&segs, d);
            let ui_c = s_sb.ui.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(app) = ui_c.upgrade() {
                    app.set_sponsor_segments(ModelRc::from(Rc::new(VecModel::from(ui_segs))));
                }
            });
        });

        // 3b. Concurrently fetch DeArrow clean title when enabled
        if s.dearrow_enabled.load(Ordering::Relaxed) {
            let s_da = s.clone();
            let vid_da = vid.clone();
            tokio::spawn(async move {
                if let Some(clean_title) = s_da.client.fetch_dearrow_title(&vid_da).await {
                    if *s_da.active_video_id.lock() != vid_da {
                        return;
                    }
                    let ui_c = s_da.ui.clone();
                    let pip_c = s_da.pip.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(app) = ui_c.upgrade() {
                            let mut card = app.get_current_video();
                            if card.id.as_str() == vid_da.as_str() {
                                card.title = SharedString::from(clean_title.as_str());
                                app.set_current_video(card);
                            }
                        }
                        if let Some(pip) = pip_c.upgrade() {
                            pip.set_video_title(SharedString::from(clean_title.as_str()));
                        }
                    });
                }
            });
        }

        // 4. Concurrently load Closed Captions (prefer English)
        if let Some(cap_track) = manifest
            .caption_tracks
            .iter()
            .find(|c| c.language.to_lowercase().starts_with("en"))
            .or_else(|| manifest.caption_tracks.first())
            .cloned()
        {
            let s_cap = s.clone();
            let vid_cap = vid.clone();
            tokio::spawn(async move {
                let cues = s_cap.client.fetch_captions(&cap_track.base_url).await;
                if *s_cap.active_video_id.lock() == vid_cap {
                    *s_cap.active_captions.lock() = cues;
                }
            });
        }

        // 5. Load Up Next + Smart Prefetch Next Video + Likes/Comments concurrently in background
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
                if *s_rel.active_video_id.lock() == vid_rel {
                    *s_rel.active_related.lock() = related.clone();
                    spawn_prefetch_next(s_rel.clone());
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
            1 => {
                // Local Subscriptions Feed (no Google account required)
                let subs = s.db.list_subscriptions();
                s.client.fetch_subscriptions_feed(&subs).await
            }
            2 => {
                // Local Watch History Feed
                let hist = s.db.recent_watch_history(48).unwrap_or_default();
                hist.into_iter()
                    .map(|h| VideoMetadata {
                        id: h.video_id.clone(),
                        title: h.title,
                        channel: h.channel,
                        duration: h.duration,
                        views: "Watched".to_string(),
                        published: String::new(),
                        category: "History".to_string(),
                        thumbnail_url: if h.thumbnail_url.is_empty() {
                            format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", h.video_id)
                        } else {
                            h.thumbnail_url
                        },
                        description: String::new(),
                    })
                    .collect()
            }
            3 => s.client.search("official music videos trending").await.unwrap_or_default(),
            4 => s.client.search("gaming gameplay trailers 2026").await.unwrap_or_default(),
            5 => s.client.search("technology hardware reviews science").await.unwrap_or_default(),
            6 => s.client.search("4k hdr cinema documentary nature").await.unwrap_or_default(),
            7 => s.client.search("video podcast full episode interview").await.unwrap_or_default(),
            _ => {
                let history = s.db.recent_watch_history(12).unwrap_or_default();
                let affinities = s.db.channel_affinities().unwrap_or_default();
                s.client
                    .recommend_for_user(&history, &affinities)
                    .await
                    .unwrap_or_default()
            }
        };

        let videos = if topic_idx == 0 && s.focus_mode.load(Ordering::Relaxed) {
            videos
                .into_iter()
                .filter(|v| {
                    let dur = parse_duration_to_secs(&v.duration);
                    let short_tag = v.title.to_lowercase().contains("#short");
                    !short_tag && (dur == 0 || dur > 65)
                })
                .take(6)
                .collect()
        } else {
            videos
        };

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

fn map_sponsor_segments(segs: &[SponsorSegment], dur_secs: f64) -> Vec<SponsorSegmentData> {
    let total = dur_secs.max(1.0);
    segs.iter()
        .map(|seg| SponsorSegmentData {
            start_ratio: (seg.start_secs / total).clamp(0.0, 1.0) as f32,
            end_ratio: (seg.end_secs / total).clamp(0.0, 1.0) as f32,
            category: SharedString::from(seg.category.as_str()),
        })
        .collect()
}

fn map_chapters(chaps: &[VideoChapter], dur_secs: f64) -> Vec<ChapterData> {
    let total = dur_secs.max(1.0);
    chaps
        .iter()
        .map(|c| ChapterData {
            title: SharedString::from(c.title.as_str()),
            time_text: SharedString::from(c.time_text.as_str()),
            start_secs: c.start_secs as i32,
            ratio: (c.start_secs as f64 / total).clamp(0.0, 1.0) as f32,
        })
        .collect()
}

fn apply_vote(s: &AppState, target: i32) {
    let Some(app) = s.ui.upgrade() else { return };
    let next = if app.get_user_vote() == target { 0 } else { target };
    app.set_user_vote(next);
    if next == 1 && s.chime_enabled.load(Ordering::Relaxed) {
        play_ui_chime(0);
    }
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

fn spawn_prefetch_next(s: AppState) {
    let Some(next) = peek_next_video(&s) else {
        return;
    };
    let next_id = next.id;
    let already_fresh = s
        .manifest_timestamps
        .lock()
        .get(&next_id)
        .map(|t| t.elapsed() < Duration::from_secs(600))
        .unwrap_or(false);
    if already_fresh {
        return;
    }
    s.rt.clone().spawn(async move {
        if let Ok(manifest) = s.client.fetch_player(&next_id).await {
            s.manifest_cache.lock().insert(next_id.clone(), manifest);
            s.manifest_timestamps.lock().insert(next_id, Instant::now());
        }
    });
}

fn save_theme_settings(app: &AppWindow, db: &Database) {
    let dl_dir = app.get_download_dir().to_string();
    let _ = ThemeSettings {
        preset_index: app.global::<Theme>().get_preset_index(),
        vibrancy_mode: app.global::<Theme>().get_vibrancy_mode().to_string(),
        ambient_mode: app.get_ambient_mode(),
        dock_width: app.get_dock_width(),
        dock_height: app.get_dock_height(),
        sponsorblock_enabled: app.get_sponsorblock_enabled(),
        sb_sponsor: app.get_sb_sponsor(),
        sb_intro: app.get_sb_intro(),
        sb_outro: app.get_sb_outro(),
        sb_selfpromo: app.get_sb_selfpromo(),
        sb_interaction: app.get_sb_interaction(),
        dearrow_enabled: app.get_dearrow_enabled(),
        resume_playback: app.get_resume_playback(),
        minimize_to_tray: app.get_minimize_to_tray(),
        history_enabled: app.get_history_enabled(),
        autoplay_up_next: app.get_autoplay_up_next(),
        captions_enabled: app.get_captions_enabled(),
        caption_font_size: app.get_caption_font_size(),
        volume: app.get_volume(),
        eq_preset: app.get_eq_preset(),
        loudness_norm: app.get_loudness_norm(),
        download_dir: if dl_dir.trim().is_empty() {
            default_download_dir()
        } else {
            dl_dir
        },
        focus_mode: app.get_focus_mode(),
        break_interval_mins: app.get_break_interval_mins(),
        night_care_enabled: app.get_night_care_enabled(),
        chime_enabled: app.get_chime_enabled(),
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

fn refresh_search_history_ui(app: &AppWindow, db: &Database) {
    let list = db.list_search_history(8);
    let model: Vec<SharedString> = list.into_iter().map(SharedString::from).collect();
    app.set_search_history(ModelRc::from(Rc::new(VecModel::from(model))));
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
