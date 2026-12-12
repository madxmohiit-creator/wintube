use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use reqwest::Client;
use rusty_h264::Decoder as H264Decoder;
use slint::{Image, SharedString, Weak};
use tokio::runtime::Runtime;
use tokio::sync::mpsc::{self, UnboundedSender};

use crate::player::audio::spawn_audio_thread;
use crate::player::mp4_demux::Mp4VideoTrack;
use crate::player::yuv::{i420_to_rgb8_buffer, sample_ambient_rgb};
use crate::{AppWindow, PipWindow};

#[derive(Debug)]
pub enum PlayerCommand {
    LoadSource {
        video_url: Option<String>,
        audio_url: Option<String>,
        user_agent: String,
        title: String,
    },
    TogglePlayPause,
    ToggleMute,
    ToggleAudioOnly,
    SeekRelative(i64),
    SeekRatio(f64),
}

struct ActiveSession {
    video_bytes: Option<Arc<Vec<u8>>>,
    audio_bytes: Arc<Vec<u8>>,
    track: Option<Arc<Mp4VideoTrack>>,
    duration_secs: f64,
    paused: Arc<AtomicBool>,
    muted: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
}

/// 100% standalone pure-Rust native media engine:
/// - Plays direct separate IOS/VISIONOS adaptive H.264 video + AAC audio tracks in sync
/// - Supports Audio-Only background mode (skips video frame decoding completely)
/// - Zero WebView, zero iframe, zero FFmpeg/mpv/yt-dlp, zero embed restrictions
pub struct VideoEngine;

impl VideoEngine {
    pub fn spawn(
        rt: Arc<Runtime>,
        ui_weak: Weak<AppWindow>,
        pip_weak: Weak<PipWindow>,
    ) -> UnboundedSender<PlayerCommand> {
        let (tx, mut rx) = mpsc::unbounded_channel::<PlayerCommand>();
        let http = Client::builder()
            .timeout(Duration::from_secs(45))
            .build()
            .unwrap_or_else(|_| Client::new());

        rt.spawn(async move {
            let mut is_playing = false;
            let mut is_muted = false;
            let mut audio_only = false;
            let mut position_ms: u64 = 0;
            let mut active: Option<ActiveSession> = None;

            while let Some(cmd) = rx.recv().await {
                match cmd {
                    PlayerCommand::LoadSource {
                        video_url,
                        audio_url,
                        user_agent,
                        title,
                    } => {
                        if let Some(prev) = active.take() {
                            prev.stop.store(true, Ordering::Relaxed);
                        }

                        position_ms = 0;
                        is_playing = true;

                        let ui_c = ui_weak.clone();
                        let pip_c = pip_weak.clone();
                        let t_clone = title.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(app) = ui_c.upgrade() {
                                app.set_is_playing(true);
                                app.set_playback_progress(0.0);
                                app.set_current_time_text(SharedString::from("0:00"));
                            }
                            if let Some(pip) = pip_c.upgrade() {
                                pip.set_video_title(SharedString::from(t_clone.as_str()));
                                pip.set_is_playing(true);
                            }
                        });

                        // Fetch adaptive video + adaptive audio concurrently using the matching native client UA
                        let (vid_res, aud_res) = tokio::join!(
                            async {
                                if let Some(v_url) = &video_url {
                                    fetch_media_bytes(&http, v_url, &user_agent).await.ok()
                                } else {
                                    None
                                }
                            },
                            async {
                                if let Some(a_url) = &audio_url {
                                    fetch_media_bytes(&http, a_url, &user_agent).await.ok()
                                } else {
                                    None
                                }
                            }
                        );

                        let video_bytes = vid_res.map(Arc::new);
                        // If no separate audio stream was provided (e.g. muxed offline MP4), reuse video bytes for audio
                        let audio_bytes = match (aud_res, &video_bytes) {
                            (Some(a), _) => Arc::new(a),
                            (None, Some(v)) => v.clone(),
                            (None, None) => continue,
                        };

                        let track = video_bytes
                            .as_ref()
                            .and_then(|vb| Mp4VideoTrack::parse(vb).ok())
                            .map(Arc::new);
                        let duration_secs = track
                            .as_ref()
                            .map(|t| t.duration_secs)
                            .unwrap_or(240.0)
                            .max(1.0);

                        let paused = Arc::new(AtomicBool::new(false));
                        let muted = Arc::new(AtomicBool::new(is_muted));
                        let stop = Arc::new(AtomicBool::new(false));

                        spawn_playback_workers(
                            video_bytes.clone(),
                            audio_bytes.clone(),
                            track.clone(),
                            0,
                            audio_only,
                            paused.clone(),
                            muted.clone(),
                            stop.clone(),
                            ui_weak.clone(),
                            pip_weak.clone(),
                        );

                        active = Some(ActiveSession {
                            video_bytes,
                            audio_bytes,
                            track,
                            duration_secs,
                            paused,
                            muted,
                            stop,
                        });
                    }
                    PlayerCommand::TogglePlayPause => {
                        is_playing = !is_playing;
                        if let Some(sess) = &active {
                            sess.paused.store(!is_playing, Ordering::Relaxed);
                        }
                        let ui_c = ui_weak.clone();
                        let pip_c = pip_weak.clone();
                        let playing_now = is_playing;
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(app) = ui_c.upgrade() {
                                app.set_is_playing(playing_now);
                            }
                            if let Some(pip) = pip_c.upgrade() {
                                pip.set_is_playing(playing_now);
                            }
                        });
                    }
                    PlayerCommand::ToggleMute => {
                        is_muted = !is_muted;
                        if let Some(sess) = &active {
                            sess.muted.store(is_muted, Ordering::Relaxed);
                        }
                        let ui_c = ui_weak.clone();
                        let muted_now = is_muted;
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(app) = ui_c.upgrade() {
                                app.set_is_muted(muted_now);
                            }
                        });
                    }
                    PlayerCommand::ToggleAudioOnly => {
                        audio_only = !audio_only;
                        let ui_c = ui_weak.clone();
                        let ao_now = audio_only;
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(app) = ui_c.upgrade() {
                                app.set_audio_only(ao_now);
                            }
                        });
                        if let Some(prev) = active.take() {
                            prev.stop.store(true, Ordering::Relaxed);
                            let paused = Arc::new(AtomicBool::new(!is_playing));
                            let muted = Arc::new(AtomicBool::new(is_muted));
                            let stop = Arc::new(AtomicBool::new(false));
                            spawn_playback_workers(
                                prev.video_bytes.clone(),
                                prev.audio_bytes.clone(),
                                prev.track.clone(),
                                position_ms,
                                audio_only,
                                paused.clone(),
                                muted.clone(),
                                stop.clone(),
                                ui_weak.clone(),
                                pip_weak.clone(),
                            );
                            active = Some(ActiveSession {
                                video_bytes: prev.video_bytes,
                                audio_bytes: prev.audio_bytes,
                                track: prev.track,
                                duration_secs: prev.duration_secs,
                                paused,
                                muted,
                                stop,
                            });
                        }
                    }
                    PlayerCommand::SeekRelative(delta_secs) => {
                        if let Some(prev) = active.take() {
                            prev.stop.store(true, Ordering::Relaxed);
                            let total_ms = (prev.duration_secs * 1000.0) as u64;
                            position_ms = (position_ms as i64 + delta_secs * 1000)
                                .clamp(0, total_ms as i64) as u64;

                            let paused = Arc::new(AtomicBool::new(!is_playing));
                            let muted = Arc::new(AtomicBool::new(is_muted));
                            let stop = Arc::new(AtomicBool::new(false));

                            spawn_playback_workers(
                                prev.video_bytes.clone(),
                                prev.audio_bytes.clone(),
                                prev.track.clone(),
                                position_ms,
                                audio_only,
                                paused.clone(),
                                muted.clone(),
                                stop.clone(),
                                ui_weak.clone(),
                                pip_weak.clone(),
                            );

                            active = Some(ActiveSession {
                                video_bytes: prev.video_bytes,
                                audio_bytes: prev.audio_bytes,
                                track: prev.track,
                                duration_secs: prev.duration_secs,
                                paused,
                                muted,
                                stop,
                            });
                        }
                    }
                    PlayerCommand::SeekRatio(ratio) => {
                        if let Some(prev) = active.take() {
                            prev.stop.store(true, Ordering::Relaxed);
                            let total_ms = (prev.duration_secs * 1000.0) as u64;
                            position_ms = ((ratio.clamp(0.0, 1.0)) * total_ms as f64) as u64;

                            let paused = Arc::new(AtomicBool::new(!is_playing));
                            let muted = Arc::new(AtomicBool::new(is_muted));
                            let stop = Arc::new(AtomicBool::new(false));

                            spawn_playback_workers(
                                prev.video_bytes.clone(),
                                prev.audio_bytes.clone(),
                                prev.track.clone(),
                                position_ms,
                                audio_only,
                                paused.clone(),
                                muted.clone(),
                                stop.clone(),
                                ui_weak.clone(),
                                pip_weak.clone(),
                            );

                            active = Some(ActiveSession {
                                video_bytes: prev.video_bytes,
                                audio_bytes: prev.audio_bytes,
                                track: prev.track,
                                duration_secs: prev.duration_secs,
                                paused,
                                muted,
                                stop,
                            });
                        }
                    }
                }
            }
        });

        tx
    }
}

async fn fetch_media_bytes(http: &Client, source: &str, user_agent: &str) -> anyhow::Result<Vec<u8>> {
    if source.starts_with("http://") || source.starts_with("https://") {
        let resp = http
            .get(source)
            .header("User-Agent", user_agent)
            .send()
            .await?
            .error_for_status()?;
        Ok(resp.bytes().await?.to_vec())
    } else {
        Ok(tokio::fs::read(source).await?)
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_playback_workers(
    video_bytes: Option<Arc<Vec<u8>>>,
    audio_bytes: Arc<Vec<u8>>,
    track_opt: Option<Arc<Mp4VideoTrack>>,
    start_ms: u64,
    audio_only: bool,
    paused: Arc<AtomicBool>,
    muted: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    ui_weak: Weak<AppWindow>,
    pip_weak: Weak<PipWindow>,
) {
    // 1. Standalone pure-Rust AAC/MP4 audio output thread (Symphonia + CPAL WASAPI)
    let _audio = spawn_audio_thread(
        audio_bytes,
        start_ms / 1000,
        paused.clone(),
        muted,
        stop.clone(),
    );

    if audio_only {
        return;
    }

    let (Some(media_bytes), Some(track)) = (video_bytes, track_opt) else {
        return;
    };

    // 2. Standalone pure-Rust H.264 video decoding & frame pacing thread (rusty_h264 + BT.709 YUV->RGB)
    std::thread::spawn(move || {
        let mut decoder = H264Decoder::new();
        let start_idx = track.find_keyframe_index_for_ms(start_ms);
        let base_pts = track.samples.get(start_idx).map(|s| s.pts_ms).unwrap_or(0);
        let total_ms = (track.duration_secs * 1000.0).max(1.0);
        let mut clock_origin = Instant::now();
        let mut paused_accum = Duration::ZERO;

        for idx in start_idx..track.samples.len() {
            if stop.load(Ordering::Relaxed) {
                break;
            }

            if paused.load(Ordering::Relaxed) {
                let pause_start = Instant::now();
                while paused.load(Ordering::Relaxed) && !stop.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(20));
                }
                paused_accum += pause_start.elapsed();
                if stop.load(Ordering::Relaxed) {
                    break;
                }
            }

            let sample = &track.samples[idx];
            let Some(au) = track.extract_annex_b_sample(&media_bytes, idx, idx == start_idx) else {
                continue;
            };

            if let Ok(Some(frame)) = decoder.decode(&au) {
                let target_elapsed = Duration::from_millis(sample.pts_ms.saturating_sub(base_pts));
                let actual_elapsed = clock_origin.elapsed().saturating_sub(paused_accum);
                if target_elapsed > actual_elapsed {
                    let wait = target_elapsed - actual_elapsed;
                    if wait < Duration::from_secs(2) {
                        std::thread::sleep(wait);
                    } else {
                        clock_origin = Instant::now();
                        paused_accum = Duration::ZERO;
                    }
                }

                let rgb_buf = i420_to_rgb8_buffer(
                    frame.width as usize,
                    frame.height as usize,
                    &frame.y,
                    &frame.u,
                    &frame.v,
                );

                let ambient_update = if idx % 8 == 0 {
                    Some(sample_ambient_rgb(
                        frame.width as usize,
                        frame.height as usize,
                        &frame.y,
                        &frame.u,
                        &frame.v,
                    ))
                } else {
                    None
                };

                let ui_c = ui_weak.clone();
                let pip_c = pip_weak.clone();
                let elapsed_secs = sample.pts_ms / 1000;
                let progress = (sample.pts_ms as f64 / total_ms).clamp(0.0, 1.0) as f32;

                let _ = slint::invoke_from_event_loop(move || {
                    let img = Image::from_rgb8(rgb_buf);
                    if let Some(app) = ui_c.upgrade() {
                        app.set_video_frame(img.clone());
                        app.set_playback_progress(progress);
                        app.set_current_time_text(SharedString::from(format!(
                            "{}:{:02}",
                            elapsed_secs / 60,
                            elapsed_secs % 60
                        )));
                        if let Some((r, g, b)) = ambient_update {
                            app.set_ambient_color(slint::Color::from_rgb_u8(r, g, b));
                        }
                    }
                    if let Some(pip) = pip_c.upgrade() {
                        pip.set_video_frame(img);
                    }
                });
            }
        }
    });
}
