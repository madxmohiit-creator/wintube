pub mod audio;
#[cfg(target_os = "windows")]
pub mod mf_backend;
pub mod mp4_demux;
pub mod proxy;

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use parking_lot::Mutex;
use slint::{SharedString, Weak};
use tokio::runtime::Runtime;
use tokio::sync::mpsc;

use crate::downloads::manager::companion_audio_path_for;
use crate::innertube::client::InnerTubeClient;
use crate::player::proxy::{LocalMediaProxy, ProxyStreamSpec, StreamKind};
use crate::{AppWindow, PipWindow};

#[derive(Debug, Clone)]
pub enum PlayerCommand {
    PlayStream {
        video_id: String,
        video_url: Option<String>,
        video_content_length: Option<u64>,
        video_itag: u32,
        video_height: u32,
        audio_url: Option<String>,
        audio_content_length: Option<u64>,
        user_agent: String,
        client_used: String,
        audio_only: bool,
        start_secs: Option<f64>,
    },
    PlayLocalFile {
        path: String,
        audio_only: bool,
    },
    TogglePause,
    SeekPercent(f32),
    SeekDeltaSecs(f64),
    SeekToSecs(f64),
    SetMuted(bool),
    SetVolume(f32),
    SetSpeed(f32),
    SetAudioOnly(bool),
    SetEqPreset(u8),
    SetLoudnessNorm(bool),
    Stop,
}

#[derive(Debug, Clone, Default)]
pub struct PlaybackSnapshot {
    pub active: bool,
    pub position_ms: u64,
    pub duration_secs: f64,
    pub paused: bool,
    pub eof: bool,
}

#[cfg(target_os = "windows")]
#[derive(Clone)]
struct TelemetryRefs {
    duration_secs: Arc<Mutex<f64>>,
    position_ms: Arc<AtomicU64>,
    paused: Arc<AtomicBool>,
    eof: Arc<AtomicBool>,
    spectrum_lo: Arc<AtomicU64>,
    spectrum_hi: Arc<AtomicU64>,
}

#[derive(Clone)]
pub struct VideoEngine {
    tx: mpsc::UnboundedSender<PlayerCommand>,
    #[cfg(target_os = "windows")]
    telemetry: Arc<Mutex<Option<TelemetryRefs>>>,
}

impl VideoEngine {
    pub fn spawn(
        rt: Arc<Runtime>,
        innertube: Arc<InnerTubeClient>,
        ui_weak: Weak<AppWindow>,
        pip_weak: Weak<PipWindow>,
        pip_open: Arc<AtomicBool>,
        initial_volume: f32,
        initial_eq_preset: u8,
        initial_loudness_norm: bool,
    ) -> Self {
        let (tx, mut rx) = mpsc::unbounded_channel::<PlayerCommand>();
        let proxy = LocalMediaProxy::start(&rt, innertube.http_client().clone(), innertube).ok();

        #[cfg(target_os = "windows")]
        let telemetry: Arc<Mutex<Option<TelemetryRefs>>> = Arc::new(Mutex::new(None));
        #[cfg(target_os = "windows")]
        let tel_loop = telemetry.clone();

        struct ActiveSession {
            proxy_ids: Vec<u64>,
            #[cfg(target_os = "windows")]
            mf: Option<mf_backend::MfSessionHandles>,
        }
        impl ActiveSession {
            fn stop(&mut self, proxy_ref: &Option<Arc<LocalMediaProxy>>) {
                #[cfg(target_os = "windows")]
                if let Some(h) = self.mf.take() {
                    h.stop.store(true, Ordering::Relaxed);
                }
                if let Some(p) = proxy_ref {
                    for id in self.proxy_ids.drain(..) {
                        p.unregister(id);
                    }
                }
            }
        }

        let rt_handle = rt.handle().clone();
        rt.spawn(async move {
            let mut session = ActiveSession {
                proxy_ids: Vec::new(),
                #[cfg(target_os = "windows")]
                mf: None,
            };
            let mut muted = false;
            let mut volume = initial_volume.clamp(0.0, 1.0);
            let mut speed = 1.0f32;
            let mut eq_preset = initial_eq_preset.min(4);
            let mut loudness_norm = initial_loudness_norm;
            let session_gen = Arc::new(AtomicU64::new(0));

            while let Some(cmd) = rx.recv().await {
                match cmd {
                    PlayerCommand::PlayStream {
                        video_id,
                        video_url,
                        video_content_length,
                        video_itag,
                        video_height,
                        audio_url,
                        audio_content_length,
                        user_agent,
                        client_used,
                        audio_only: req_audio_only,
                        start_secs,
                    } => {
                        let gen_id = session_gen.fetch_add(1, Ordering::AcqRel) + 1;
                        session.stop(&proxy);
                        #[cfg(target_os = "windows")]
                        {
                            *tel_loop.lock() = None;
                        }
                        set_ui_playing(&ui_weak, true, "Connecting GPU stream...");

                        let Some(p) = proxy.as_ref() else {
                            set_ui_playing(&ui_weak, false, "Local media proxy unavailable");
                            continue;
                        };

                        let (proxied_video, video_stream_ref) = if !req_audio_only {
                            if let Some(v_url) = video_url {
                                let (pid, local_url) = p
                                    .register(
                                        ProxyStreamSpec {
                                            url: v_url,
                                            content_length: video_content_length,
                                            user_agent: user_agent.clone(),
                                            content_type: "video/mp4".to_string(),
                                            video_id: Some(video_id.clone()),
                                            client_used: Some(client_used.clone()),
                                            kind: StreamKind::Video {
                                                target_itag: video_itag,
                                                target_height: video_height,
                                            },
                                        },
                                        "mp4",
                                    )
                                    .await;
                                session.proxy_ids.push(pid);
                                (Some(local_url), p.get_stream(pid))
                            } else {
                                (None, None)
                            }
                        } else {
                            (None, None)
                        };

                        let proxied_audio = if let Some(a_url) = audio_url {
                            let (pid, local_url) = p
                                .register(
                                    ProxyStreamSpec {
                                        url: a_url,
                                        content_length: audio_content_length,
                                        user_agent,
                                        content_type: "audio/mp4".to_string(),
                                        video_id: Some(video_id),
                                        client_used: Some(client_used),
                                        kind: StreamKind::Audio,
                                    },
                                    "m4a",
                                )
                                .await;
                            session.proxy_ids.push(pid);
                            Some(local_url)
                        } else {
                            None
                        };

                        #[cfg(target_os = "windows")]
                        {
                            let ui_err = ui_weak.clone();
                            let gen_ref = session_gen.clone();
                            let on_fail = Arc::new(move |msg: String| {
                                if gen_ref.load(Ordering::Acquire) == gen_id {
                                    set_ui_playing(
                                        &ui_err,
                                        false,
                                        &format!("Playback error: {msg}"),
                                    );
                                }
                            });
                            let handles = mf_backend::spawn_mf_playback(
                                proxied_video,
                                video_stream_ref,
                                proxied_audio,
                                rt_handle.clone(),
                                req_audio_only,
                                muted,
                                volume,
                                speed,
                                eq_preset,
                                loudness_norm,
                                ui_weak.clone(),
                                pip_weak.clone(),
                                pip_open.clone(),
                                on_fail,
                            );
                            if let Some(secs) = start_secs {
                                if secs >= 3.0 {
                                    handles.request_seek((secs * 1000.0) as u64);
                                }
                            }
                            *tel_loop.lock() = Some(TelemetryRefs {
                                duration_secs: handles.duration_secs.clone(),
                                position_ms: handles.position_ms.clone(),
                                paused: handles.paused.clone(),
                                eof: handles.eof.clone(),
                                spectrum_lo: handles.spectrum_lo.clone(),
                                spectrum_hi: handles.spectrum_hi.clone(),
                            });
                            session.mf = Some(handles);
                        }

                        #[cfg(not(target_os = "windows"))]
                        {
                            let _ = (
                                gen_id,
                                proxied_video,
                                video_stream_ref,
                                proxied_audio,
                                start_secs,
                                volume,
                                speed,
                                eq_preset,
                                loudness_norm,
                            );
                            set_ui_playing(
                                &ui_weak,
                                false,
                                "Hardware playback requires Windows Media Foundation",
                            );
                        }
                    }

                    PlayerCommand::PlayLocalFile {
                        path,
                        audio_only: req_audio_only,
                    } => {
                        let gen_id = session_gen.fetch_add(1, Ordering::AcqRel) + 1;
                        session.stop(&proxy);
                        #[cfg(target_os = "windows")]
                        {
                            *tel_loop.lock() = None;
                        }
                        if !Path::new(&path).exists() {
                            set_ui_playing(&ui_weak, false, "Offline file not found on disk");
                            continue;
                        }

                        let is_audio_file = path.to_lowercase().ends_with(".m4a")
                            || path.to_lowercase().ends_with(".mp3")
                            || path.to_lowercase().ends_with(".aac");

                        let (vid_src, aud_src) = if is_audio_file || req_audio_only {
                            let companion = companion_audio_path_for(&path)
                                .filter(|c| Path::new(c).exists())
                                .unwrap_or_else(|| path.clone());
                            (None, Some(companion))
                        } else {
                            let companion = companion_audio_path_for(&path)
                                .filter(|c| Path::new(c).exists());
                            (Some(path), companion)
                        };

                        set_ui_playing(&ui_weak, true, "Opening offline file...");

                        #[cfg(target_os = "windows")]
                        {
                            let ui_err = ui_weak.clone();
                            let gen_ref = session_gen.clone();
                            let on_fail = Arc::new(move |msg: String| {
                                if gen_ref.load(Ordering::Acquire) == gen_id {
                                    set_ui_playing(
                                        &ui_err,
                                        false,
                                        &format!("Offline playback error: {msg}"),
                                    );
                                }
                            });
                            let handles = mf_backend::spawn_mf_playback(
                                vid_src,
                                None,
                                aud_src,
                                rt_handle.clone(),
                                req_audio_only || is_audio_file,
                                muted,
                                volume,
                                speed,
                                eq_preset,
                                loudness_norm,
                                ui_weak.clone(),
                                pip_weak.clone(),
                                pip_open.clone(),
                                on_fail,
                            );
                            *tel_loop.lock() = Some(TelemetryRefs {
                                duration_secs: handles.duration_secs.clone(),
                                position_ms: handles.position_ms.clone(),
                                paused: handles.paused.clone(),
                                eof: handles.eof.clone(),
                                spectrum_lo: handles.spectrum_lo.clone(),
                                spectrum_hi: handles.spectrum_hi.clone(),
                            });
                            session.mf = Some(handles);
                        }

                        #[cfg(not(target_os = "windows"))]
                        {
                            let _ = (gen_id, vid_src, aud_src);
                            set_ui_playing(
                                &ui_weak,
                                false,
                                "Hardware playback requires Windows Media Foundation",
                            );
                        }
                    }

                    PlayerCommand::TogglePause => {
                        #[cfg(target_os = "windows")]
                        if let Some(h) = &session.mf {
                            let next_paused = !h.paused.load(Ordering::Relaxed);
                            h.paused.store(next_paused, Ordering::Relaxed);
                            let ui_c = ui_weak.clone();
                            let pip_c = pip_weak.clone();
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(app) = ui_c.upgrade() {
                                    app.set_is_playing(!next_paused);
                                }
                                if let Some(pip) = pip_c.upgrade() {
                                    pip.set_is_playing(!next_paused);
                                }
                            });
                        }
                    }

                    PlayerCommand::SeekPercent(pct) => {
                        #[cfg(target_os = "windows")]
                        if let Some(h) = &session.mf {
                            let dur_ms = (*h.duration_secs.lock() * 1000.0).max(1000.0);
                            let target = (pct.clamp(0.0, 1.0) as f64 * dur_ms) as u64;
                            h.request_seek(target);
                            update_ui_seek(&ui_weak, target, dur_ms);
                        }
                        #[cfg(not(target_os = "windows"))]
                        let _ = pct;
                    }

                    PlayerCommand::SeekDeltaSecs(delta) => {
                        #[cfg(target_os = "windows")]
                        if let Some(h) = &session.mf {
                            let dur_ms = (*h.duration_secs.lock() * 1000.0).max(1000.0);
                            let cur = h.position_ms.load(Ordering::Relaxed) as f64;
                            let target = (cur + delta * 1000.0).clamp(0.0, dur_ms) as u64;
                            h.request_seek(target);
                            update_ui_seek(&ui_weak, target, dur_ms);
                        }
                        #[cfg(not(target_os = "windows"))]
                        let _ = delta;
                    }

                    PlayerCommand::SeekToSecs(secs) => {
                        #[cfg(target_os = "windows")]
                        if let Some(h) = &session.mf {
                            let dur_ms = (*h.duration_secs.lock() * 1000.0).max(1000.0);
                            let target = (secs.max(0.0) * 1000.0).clamp(0.0, dur_ms) as u64;
                            h.request_seek(target);
                            update_ui_seek(&ui_weak, target, dur_ms);
                        }
                        #[cfg(not(target_os = "windows"))]
                        let _ = secs;
                    }

                    PlayerCommand::SetMuted(m) => {
                        muted = m;
                        #[cfg(target_os = "windows")]
                        if let Some(h) = &session.mf {
                            h.muted.store(m, Ordering::Relaxed);
                        }
                    }

                    PlayerCommand::SetVolume(v) => {
                        volume = v.clamp(0.0, 1.0);
                        #[cfg(target_os = "windows")]
                        if let Some(h) = &session.mf {
                            h.volume_bits.store(volume.to_bits(), Ordering::Relaxed);
                        }
                    }

                    PlayerCommand::SetSpeed(s) => {
                        speed = s.clamp(0.5, 2.0);
                        #[cfg(target_os = "windows")]
                        if let Some(h) = &session.mf {
                            h.speed_bits.store(speed.to_bits(), Ordering::Relaxed);
                        }
                    }

                    PlayerCommand::SetAudioOnly(ao) => {
                        #[cfg(target_os = "windows")]
                        if let Some(h) = &session.mf {
                            h.audio_only.store(ao, Ordering::Relaxed);
                        }
                        #[cfg(not(target_os = "windows"))]
                        let _ = ao;
                    }

                    PlayerCommand::SetEqPreset(preset) => {
                        eq_preset = preset.min(4);
                        #[cfg(target_os = "windows")]
                        if let Some(h) = &session.mf {
                            h.eq_preset.store(eq_preset, Ordering::Relaxed);
                        }
                    }

                    PlayerCommand::SetLoudnessNorm(enabled) => {
                        loudness_norm = enabled;
                        #[cfg(target_os = "windows")]
                        if let Some(h) = &session.mf {
                            h.loudness_norm.store(enabled, Ordering::Relaxed);
                        }
                    }

                    PlayerCommand::Stop => {
                        session_gen.fetch_add(1, Ordering::AcqRel);
                        session.stop(&proxy);
                        #[cfg(target_os = "windows")]
                        {
                            *tel_loop.lock() = None;
                        }
                    }
                }
            }
        });

        Self {
            tx,
            #[cfg(target_os = "windows")]
            telemetry,
        }
    }

    pub fn send(&self, cmd: PlayerCommand) {
        let _ = self.tx.send(cmd);
    }

    pub fn snapshot(&self) -> PlaybackSnapshot {
        #[cfg(target_os = "windows")]
        {
            if let Some(t) = self.telemetry.lock().as_ref() {
                return PlaybackSnapshot {
                    active: true,
                    position_ms: t.position_ms.load(Ordering::Relaxed),
                    duration_secs: *t.duration_secs.lock(),
                    paused: t.paused.load(Ordering::Relaxed),
                    eof: t.eof.load(Ordering::Acquire),
                };
            }
        }
        PlaybackSnapshot::default()
    }

    pub fn spectrum(&self) -> (f32, [f32; 12]) {
        #[cfg(target_os = "windows")]
        {
            if let Some(t) = self.telemetry.lock().as_ref() {
                if !t.paused.load(Ordering::Relaxed) {
                    let lo = t.spectrum_lo.load(Ordering::Relaxed);
                    let hi = t.spectrum_hi.load(Ordering::Relaxed);
                    return audio::unpack_spectrum(lo, hi);
                }
            }
        }
        (0.0, [0.0; 12])
    }
}

fn set_ui_playing(ui_weak: &Weak<AppWindow>, playing: bool, status: &str) {
    let ui_c = ui_weak.clone();
    let msg = status.to_string();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(app) = ui_c.upgrade() {
            app.set_is_playing(playing);
            app.set_player_status(SharedString::from(msg.as_str()));
        }
    });
}

#[cfg(target_os = "windows")]
fn update_ui_seek(ui_weak: &Weak<AppWindow>, target_ms: u64, dur_ms: f64) {
    let sec = target_ms / 1000;
    let ts = format!("{}:{:02}", sec / 60, sec % 60);
    let progress = (target_ms as f64 / dur_ms.max(1.0)).clamp(0.0, 1.0) as f32;
    let ui_c = ui_weak.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(app) = ui_c.upgrade() {
            app.set_playback_progress(progress);
            app.set_current_time_text(SharedString::from(ts.as_str()));
        }
    });
}
