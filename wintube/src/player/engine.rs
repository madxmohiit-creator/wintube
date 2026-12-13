use std::io::{Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::sync_channel;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use reqwest::Client;
use rusty_h264::Decoder as H264Decoder;
use slint::{Image, Rgba8Pixel, SharedPixelBuffer, SharedString, Weak};
use symphonia::core::io::MediaSource;
use tokio::runtime::Runtime;
use tokio::sync::mpsc::{self, UnboundedSender};

use crate::innertube::client::InnerTubeClient;
use crate::player::audio::spawn_audio_thread;
#[cfg(target_os = "windows")]
use crate::player::mf_backend::{spawn_mf_playback, MfSessionHandles};
use crate::player::mp4_demux::Mp4VideoTrack;
use crate::player::proxy::{LocalMediaProxy, ProxyStreamSpec, StreamKind};
use crate::player::yuv::{i420_to_rgba8_buffer, sample_ambient_rgb};
use crate::{AppWindow, PipWindow};

#[cfg(target_os = "windows")]
#[link(name = "winmm")]
extern "system" {
    fn timeBeginPeriod(uPeriod: u32) -> u32;
    fn timeEndPeriod(uPeriod: u32) -> u32;
}

/// Raises Windows kernel sleep precision from 15.6 ms to 1 ms while video is playing,
/// eliminating 24/30/60 fps frame-pacing judder.
struct HighResTimerGuard;

impl HighResTimerGuard {
    fn enable() -> Self {
        #[cfg(target_os = "windows")]
        unsafe {
            timeBeginPeriod(1);
        }
        Self
    }
}

impl Drop for HighResTimerGuard {
    fn drop(&mut self) {
        #[cfg(target_os = "windows")]
        unsafe {
            timeEndPeriod(1);
        }
    }
}

#[derive(Debug)]
pub enum PlayerCommand {
    LoadSource {
        video_url: Option<String>,
        audio_url: Option<String>,
        video_len: Option<u64>,
        audio_len: Option<u64>,
        user_agent: String,
        title: String,
        video_id: Option<String>,
        target_itag: u32,
        target_height: u32,
        client_used: Option<String>,
    },
    #[cfg(target_os = "windows")]
    FallbackSoftware {
        session_id: u64,
        video_url: Option<String>,
        audio_url: Option<String>,
        video_len: Option<u64>,
        audio_len: Option<u64>,
        user_agent: String,
        reason: String,
    },
    Stop,
    TogglePlayPause,
    ToggleMute,
    ToggleAudioOnly,
    SeekRelative(i64),
    SeekRatio(f64),
}

struct JumpWindow {
    start: u64,
    data: Vec<u8>,
    eof: bool,
    generation: u64,
}

struct GrowingInner {
    data: Vec<u8>,
    total_len: Option<u64>,
    eof: bool,
    failed: bool,
    error_msg: Option<String>,
    jump: Option<JumpWindow>,
    jump_gen: u64,
}

/// Thread-safe seekable streaming byte buffer (used by the pure-Rust software fallback path).
pub struct GrowingMediaBuffer {
    inner: Mutex<GrowingInner>,
    cv: Condvar,
    jump_tx: Mutex<Option<UnboundedSender<(u64, u64)>>>,
}

impl GrowingMediaBuffer {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(GrowingInner {
                data: Vec::with_capacity(2 * 1024 * 1024),
                total_len: None,
                eof: false,
                failed: false,
                error_msg: None,
                jump: None,
                jump_gen: 0,
            }),
            cv: Condvar::new(),
            jump_tx: Mutex::new(None),
        })
    }

    pub fn attach_jump_sender(&self, tx: UnboundedSender<(u64, u64)>) {
        if let Ok(mut g) = self.jump_tx.lock() {
            *g = Some(tx);
        }
    }

    pub fn set_total_len(&self, total: u64) {
        if let Ok(mut g) = self.inner.lock() {
            g.total_len = Some(total);
            let target = (total as usize).min(32 * 1024 * 1024);
            if g.data.capacity() < target {
                let extra = target.saturating_sub(g.data.len());
                g.data.reserve(extra);
            }
            self.cv.notify_all();
        }
    }

    pub fn append(&self, chunk: &[u8]) {
        if chunk.is_empty() {
            return;
        }
        if let Ok(mut g) = self.inner.lock() {
            g.data.extend_from_slice(chunk);
            self.cv.notify_all();
        }
    }

    pub fn append_jump(&self, generation: u64, chunk: &[u8]) {
        if chunk.is_empty() {
            return;
        }
        if let Ok(mut g) = self.inner.lock() {
            if let Some(jw) = g.jump.as_mut() {
                if jw.generation == generation {
                    jw.data.extend_from_slice(chunk);
                    self.cv.notify_all();
                }
            }
        }
    }

    pub fn mark_jump_eof(&self, generation: u64) {
        if let Ok(mut g) = self.inner.lock() {
            if let Some(jw) = g.jump.as_mut() {
                if jw.generation == generation {
                    jw.eof = true;
                    self.cv.notify_all();
                }
            }
        }
    }

    pub fn mark_eof(&self) {
        if let Ok(mut g) = self.inner.lock() {
            if g.total_len.is_none() {
                g.total_len = Some(g.data.len() as u64);
            }
            g.eof = true;
            self.cv.notify_all();
        }
    }

    pub fn mark_failed(&self, msg: String) {
        if let Ok(mut g) = self.inner.lock() {
            g.failed = true;
            g.eof = true;
            g.error_msg = Some(msg);
            self.cv.notify_all();
        }
    }

    pub fn byte_len(&self) -> Option<u64> {
        self.inner.lock().ok().and_then(|g| g.total_len)
    }

    pub fn error_message(&self) -> Option<String> {
        self.inner.lock().ok().and_then(|g| g.error_msg.clone())
    }

    pub fn is_finished(&self) -> bool {
        self.inner.lock().map(|g| g.eof || g.failed).unwrap_or(true)
    }

    pub fn ensure_offset_accessible(&self, offset: u64) {
        let mut to_send: Option<(u64, u64)> = None;
        if let Ok(mut g) = self.inner.lock() {
            let head_len = g.data.len() as u64;
            if offset <= head_len.saturating_add(512 * 1024) || g.eof {
                return;
            }
            if let Some(jw) = &g.jump {
                let jend = jw.start.saturating_add(jw.data.len() as u64);
                if offset >= jw.start
                    && (offset < jend || (!jw.eof && offset <= jend.saturating_add(1024 * 1024)))
                {
                    return;
                }
            }
            let aligned_start = offset.saturating_sub(128 * 1024).max(head_len);
            g.jump_gen = g.jump_gen.wrapping_add(1);
            let gen_id = g.jump_gen;
            g.jump = Some(JumpWindow {
                start: aligned_start,
                data: Vec::with_capacity(2 * 1024 * 1024),
                eof: false,
                generation: gen_id,
            });
            to_send = Some((gen_id, aligned_start));
        }

        if let Some(msg) = to_send {
            if let Ok(tx_g) = self.jump_tx.lock() {
                if let Some(tx) = tx_g.as_ref() {
                    let _ = tx.send(msg);
                }
            }
        }
    }

    pub fn wait_for_at_least(&self, needed: usize, stop: &AtomicBool, max_wait: Duration) -> bool {
        let deadline = Instant::now() + max_wait;
        let Ok(mut g) = self.inner.lock() else {
            return false;
        };
        while g.data.len() < needed && !g.eof && !g.failed && !stop.load(Ordering::Relaxed) {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let wait_for = (deadline - now).min(Duration::from_millis(25));
            let (guard, _) = match self.cv.wait_timeout(g, wait_for) {
                Ok(res) => res,
                Err(_) => return false,
            };
            g = guard;
        }
        !g.data.is_empty() && !stop.load(Ordering::Relaxed)
    }

    pub fn with_bytes<R>(&self, f: impl FnOnce(&[u8]) -> R) -> Option<R> {
        self.inner.lock().ok().map(|g| f(&g.data))
    }

    pub fn read_exact_slice(
        &self,
        offset: usize,
        size: usize,
        stop: &AtomicBool,
        max_wait: Duration,
    ) -> Option<Vec<u8>> {
        if size == 0 {
            return Some(Vec::new());
        }
        self.ensure_offset_accessible(offset as u64);

        let deadline = Instant::now() + max_wait;
        let end = offset.checked_add(size)?;
        let Ok(mut g) = self.inner.lock() else {
            return None;
        };

        loop {
            if stop.load(Ordering::Relaxed) {
                return None;
            }
            if end <= g.data.len() {
                return Some(g.data[offset..end].to_vec());
            }
            if let Some(jw) = &g.jump {
                let off64 = offset as u64;
                if off64 >= jw.start {
                    let rel = (off64 - jw.start) as usize;
                    if let Some(rel_end) = rel.checked_add(size) {
                        if rel_end <= jw.data.len() {
                            return Some(jw.data[rel..rel_end].to_vec());
                        }
                        if jw.eof && g.eof {
                            return None;
                        }
                    }
                }
            }
            if g.eof && g.jump.as_ref().map(|j| j.eof).unwrap_or(true) {
                return None;
            }
            let now = Instant::now();
            if now >= deadline {
                return None;
            }
            let wait_for = (deadline - now).min(Duration::from_millis(25));
            let (guard, _) = match self.cv.wait_timeout(g, wait_for) {
                Ok(res) => res,
                Err(_) => return None,
            };
            g = guard;
        }
    }
}

pub struct GrowingMediaReader {
    buf: Arc<GrowingMediaBuffer>,
    pos: u64,
    stop: Arc<AtomicBool>,
}

impl GrowingMediaReader {
    pub fn new(buf: Arc<GrowingMediaBuffer>, stop: Arc<AtomicBool>) -> Self {
        Self { buf, pos: 0, stop }
    }
}

impl Read for GrowingMediaReader {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        self.buf.ensure_offset_accessible(self.pos);

        let Ok(mut g) = self.buf.inner.lock() else {
            return Ok(0);
        };
        loop {
            if self.stop.load(Ordering::Relaxed) {
                return Ok(0);
            }
            let p = self.pos as usize;
            if p < g.data.len() {
                let avail = (g.data.len() - p).min(out.len());
                out[..avail].copy_from_slice(&g.data[p..p + avail]);
                self.pos += avail as u64;
                return Ok(avail);
            }
            if let Some(jw) = &g.jump {
                if self.pos >= jw.start {
                    let rel = (self.pos - jw.start) as usize;
                    if rel < jw.data.len() {
                        let avail = (jw.data.len() - rel).min(out.len());
                        out[..avail].copy_from_slice(&jw.data[rel..rel + avail]);
                        self.pos += avail as u64;
                        return Ok(avail);
                    }
                    if jw.eof && (g.eof || g.failed) {
                        return Ok(0);
                    }
                }
            }
            if (g.eof || g.failed) && g.jump.as_ref().map(|j| j.eof).unwrap_or(true) {
                return Ok(0);
            }
            let (guard, _) = self
                .buf
                .cv
                .wait_timeout(g, Duration::from_millis(25))
                .map_err(|_| std::io::Error::new(std::io::ErrorKind::Other, "lock poisoned"))?;
            g = guard;
        }
    }
}

impl Seek for GrowingMediaReader {
    fn seek(&mut self, style: SeekFrom) -> std::io::Result<u64> {
        let target: i64 = match style {
            SeekFrom::Start(v) => v as i64,
            SeekFrom::Current(delta) => self.pos as i64 + delta,
            SeekFrom::End(delta) => {
                let len = self
                    .buf
                    .inner
                    .lock()
                    .ok()
                    .map(|g| g.total_len.unwrap_or(g.data.len() as u64))
                    .unwrap_or(0);
                len as i64 + delta
            }
        };
        if target < 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "seek before start",
            ));
        }
        self.pos = target as u64;
        self.buf.ensure_offset_accessible(self.pos);
        Ok(self.pos)
    }
}

impl MediaSource for GrowingMediaReader {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        self.buf.byte_len()
    }
}

enum ActivePlayback {
    #[cfg(target_os = "windows")]
    MediaFoundation {
        handles: MfSessionHandles,
        proxy_ids: Vec<u64>,
    },
    Software {
        video_buf: Option<Arc<GrowingMediaBuffer>>,
        audio_buf: Arc<GrowingMediaBuffer>,
        duration_secs: Arc<Mutex<f64>>,
        position_ms: Arc<AtomicU64>,
        paused: Arc<AtomicBool>,
        muted: Arc<AtomicBool>,
        load_stop: Arc<AtomicBool>,
        play_stop: Arc<AtomicBool>,
        proxy_ids: Vec<u64>,
    },
}

impl ActivePlayback {
    fn stop_and_cleanup(self, proxy: &Option<Arc<LocalMediaProxy>>) {
        match self {
            #[cfg(target_os = "windows")]
            ActivePlayback::MediaFoundation { handles, proxy_ids } => {
                handles.stop.store(true, Ordering::Relaxed);
                if let Some(p) = proxy {
                    for id in proxy_ids {
                        p.unregister(id);
                    }
                }
            }
            ActivePlayback::Software {
                load_stop,
                play_stop,
                proxy_ids,
                ..
            } => {
                play_stop.store(true, Ordering::Relaxed);
                load_stop.store(true, Ordering::Relaxed);
                if let Some(p) = proxy {
                    for id in proxy_ids {
                        p.unregister(id);
                    }
                }
            }
        }
    }
}

struct ReadyFrame {
    rgba: SharedPixelBuffer<Rgba8Pixel>,
    pts_ms: u64,
    total_ms: f64,
    ambient: Option<(u8, u8, u8)>,
}

/// Hardware-accelerated native media engine:
/// - Windows: GPU-accelerated Windows Media Foundation (`IMFSourceReader` + DXVA2/D3D11VA + native B-frame PTS ordering + instant `SetCurrentPosition` seek)
/// - Loopback `127.0.0.1` HTTP streaming proxy with 1 MB RAM prefetch cache + automatic transparent HTTP 403 InnerTube client rotation
/// - Automatic pure-Rust PTS-reordered software fallback on non-Windows or unsupported codecs
pub struct VideoEngine;

impl VideoEngine {
    pub fn spawn(
        rt: Arc<Runtime>,
        innertube: Arc<InnerTubeClient>,
        ui_weak: Weak<AppWindow>,
        pip_weak: Weak<PipWindow>,
        pip_open: Arc<AtomicBool>,
    ) -> UnboundedSender<PlayerCommand> {
        let (tx, mut rx) = mpsc::unbounded_channel::<PlayerCommand>();
        let tx_self = tx.clone();
        let http = Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .pool_max_idle_per_host(12)
            .tcp_nodelay(true)
            .build()
            .unwrap_or_else(|_| Client::new());

        let proxy = LocalMediaProxy::start(&rt, http.clone(), innertube).ok();
        let rt_loader = rt.clone();

        rt.spawn(async move {
            let mut is_playing = false;
            let mut is_muted = false;
            let mut audio_only = false;
            let mut active: Option<ActivePlayback> = None;
            let mut session_seq: u64 = 0;

            while let Some(cmd) = rx.recv().await {
                match cmd {
                    PlayerCommand::Stop => {
                        session_seq = session_seq.wrapping_add(1);
                        if let Some(prev) = active.take() {
                            prev.stop_and_cleanup(&proxy);
                        }
                        is_playing = false;
                    }
                    PlayerCommand::LoadSource {
                        video_url,
                        audio_url,
                        video_len,
                        audio_len,
                        user_agent,
                        title,
                        video_id,
                        target_itag,
                        target_height,
                        client_used,
                    } => {
                        session_seq = session_seq.wrapping_add(1);
                        let cur_session = session_seq;
                        if let Some(prev) = active.take() {
                            prev.stop_and_cleanup(&proxy);
                        }

                        is_playing = true;
                        let source_is_audio_only = video_url.is_none() && audio_url.is_some();
                        audio_only = source_is_audio_only;

                        let ui_c = ui_weak.clone();
                        let pip_c = pip_weak.clone();
                        let t_clone = title.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(app) = ui_c.upgrade() {
                                app.set_is_playing(true);
                                app.set_audio_only(source_is_audio_only);
                                app.set_playback_progress(0.0);
                                app.set_current_time_text(SharedString::from("0:00"));
                                app.set_player_status(SharedString::from(if source_is_audio_only {
                                    "Starting audio..."
                                } else {
                                    "Starting hardware stream..."
                                }));
                            }
                            if let Some(pip) = pip_c.upgrade() {
                                pip.set_video_title(SharedString::from(t_clone.as_str()));
                                pip.set_is_playing(true);
                            }
                        });

                        // Route remote HTTP(S) URLs through our 127.0.0.1 self-healing loopback proxy
                        // (local offline C:\...\file.mp4 paths go straight to Media Foundation!)
                        let mut proxy_ids: Vec<u64> = Vec::new();
                        let resolved_video = match video_url {
                            Some(url) if is_http_url(&url) => {
                                if let Some(p) = &proxy {
                                    let (id, local_url) = p
                                        .register(
                                            ProxyStreamSpec {
                                                url,
                                                content_length: video_len,
                                                user_agent: user_agent.clone(),
                                                content_type: "video/mp4".to_string(),
                                                video_id: video_id.clone(),
                                                client_used: client_used.clone(),
                                                kind: StreamKind::Video {
                                                    target_itag,
                                                    target_height: target_height.max(360),
                                                },
                                            },
                                            "mp4",
                                        )
                                        .await;
                                    proxy_ids.push(id);
                                    Some(local_url)
                                } else {
                                    Some(url)
                                }
                            }
                            other => other,
                        };

                        let resolved_audio = match audio_url {
                            Some(url) if is_http_url(&url) => {
                                if let Some(p) = &proxy {
                                    let (id, local_url) = p
                                        .register(
                                            ProxyStreamSpec {
                                                url,
                                                content_length: audio_len,
                                                user_agent: user_agent.clone(),
                                                content_type: "audio/mp4".to_string(),
                                                video_id: video_id.clone(),
                                                client_used: client_used.clone(),
                                                kind: StreamKind::Audio,
                                            },
                                            "m4a",
                                        )
                                        .await;
                                    proxy_ids.push(id);
                                    Some(local_url)
                                } else {
                                    Some(url)
                                }
                            }
                            other => other,
                        };

                        if resolved_video.is_none() && resolved_audio.is_none() {
                            set_ui_status(&ui_weak, "No playable stream URL returned by YouTube.");
                            continue;
                        }

                        #[cfg(target_os = "windows")]
                        {
                            let fb_tx = tx_self.clone();
                            let fb_vid = resolved_video.clone();
                            let fb_aud = resolved_audio.clone();
                            let fb_ua = user_agent.clone();
                            let on_fail = Arc::new(move |reason: String| {
                                let _ = fb_tx.send(PlayerCommand::FallbackSoftware {
                                    session_id: cur_session,
                                    video_url: fb_vid.clone(),
                                    audio_url: fb_aud.clone(),
                                    video_len,
                                    audio_len,
                                    user_agent: fb_ua.clone(),
                                    reason,
                                });
                            });

                            let handles = spawn_mf_playback(
                                resolved_video,
                                resolved_audio,
                                audio_only,
                                is_muted,
                                ui_weak.clone(),
                                pip_weak.clone(),
                                pip_open.clone(),
                                on_fail,
                            );

                            active = Some(ActivePlayback::MediaFoundation { handles, proxy_ids });
                        }

                        #[cfg(not(target_os = "windows"))]
                        {
                            let _ = cur_session;
                            let _ = &tx_self;
                            active = start_software_session(
                                &rt_loader,
                                &http,
                                resolved_video,
                                resolved_audio,
                                video_len,
                                audio_len,
                                user_agent,
                                is_muted,
                                audio_only,
                                proxy_ids,
                                &ui_weak,
                                &pip_weak,
                                &pip_open,
                            );
                        }
                    }
                    #[cfg(target_os = "windows")]
                    PlayerCommand::FallbackSoftware {
                        session_id,
                        video_url,
                        audio_url,
                        video_len,
                        audio_len,
                        user_agent,
                        reason,
                    } => {
                        if session_id != session_seq {
                            continue;
                        }
                        let kept_proxy_ids = match active.take() {
                            Some(ActivePlayback::MediaFoundation { handles, proxy_ids }) => {
                                handles.stop.store(true, Ordering::Relaxed);
                                proxy_ids
                            }
                            Some(other) => {
                                other.stop_and_cleanup(&proxy);
                                Vec::new()
                            }
                            None => Vec::new(),
                        };

                        let _ = reason;
                        set_ui_status(&ui_weak, "Switching to software decoder...");
                        active = start_software_session(
                            &rt_loader,
                            &http,
                            video_url,
                            audio_url,
                            video_len,
                            audio_len,
                            user_agent,
                            is_muted,
                            audio_only,
                            kept_proxy_ids,
                            &ui_weak,
                            &pip_weak,
                            &pip_open,
                        );
                    }
                    PlayerCommand::TogglePlayPause => {
                        is_playing = !is_playing;
                        match &active {
                            #[cfg(target_os = "windows")]
                            Some(ActivePlayback::MediaFoundation { handles, .. }) => {
                                handles.paused.store(!is_playing, Ordering::Relaxed);
                            }
                            Some(ActivePlayback::Software { paused, .. }) => {
                                paused.store(!is_playing, Ordering::Relaxed);
                            }
                            None => {}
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
                        match &active {
                            #[cfg(target_os = "windows")]
                            Some(ActivePlayback::MediaFoundation { handles, .. }) => {
                                handles.muted.store(is_muted, Ordering::Relaxed);
                            }
                            Some(ActivePlayback::Software { muted, .. }) => {
                                muted.store(is_muted, Ordering::Relaxed);
                            }
                            None => {}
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

                        match active.take() {
                            #[cfg(target_os = "windows")]
                            Some(ActivePlayback::MediaFoundation { handles, proxy_ids }) => {
                                handles.audio_only.store(audio_only, Ordering::Relaxed);
                                active = Some(ActivePlayback::MediaFoundation { handles, proxy_ids });
                            }
                            Some(ActivePlayback::Software {
                                video_buf,
                                audio_buf,
                                duration_secs,
                                position_ms,
                                load_stop,
                                play_stop,
                                proxy_ids,
                                ..
                            }) => {
                                play_stop.store(true, Ordering::Relaxed);
                                let resume_ms = position_ms.load(Ordering::Relaxed);
                                let paused = Arc::new(AtomicBool::new(!is_playing));
                                let muted = Arc::new(AtomicBool::new(is_muted));
                                let new_play_stop = Arc::new(AtomicBool::new(false));
                                spawn_software_playback_workers(
                                    video_buf.clone(),
                                    audio_buf.clone(),
                                    duration_secs.clone(),
                                    position_ms.clone(),
                                    resume_ms,
                                    audio_only,
                                    paused.clone(),
                                    muted.clone(),
                                    new_play_stop.clone(),
                                    ui_weak.clone(),
                                    pip_weak.clone(),
                                    pip_open.clone(),
                                );
                                active = Some(ActivePlayback::Software {
                                    video_buf,
                                    audio_buf,
                                    duration_secs,
                                    position_ms,
                                    paused,
                                    muted,
                                    load_stop,
                                    play_stop: new_play_stop,
                                    proxy_ids,
                                });
                            }
                            None => {}
                        }
                    }
                    PlayerCommand::SeekRelative(delta_secs) => match active.take() {
                        #[cfg(target_os = "windows")]
                        Some(ActivePlayback::MediaFoundation { handles, proxy_ids }) => {
                            let dur = handles.duration_secs.lock().map(|g| *g).unwrap_or(240.0);
                            let total_ms = (dur * 1000.0) as u64;
                            let cur_ms = handles.position_ms.load(Ordering::Relaxed);
                            let target_ms = (cur_ms as i64 + delta_secs * 1000)
                                .clamp(0, total_ms as i64) as u64;
                            handles.request_seek(target_ms);
                            active = Some(ActivePlayback::MediaFoundation { handles, proxy_ids });
                        }
                        Some(ActivePlayback::Software {
                            video_buf,
                            audio_buf,
                            duration_secs,
                            position_ms,
                            load_stop,
                            play_stop,
                            proxy_ids,
                            ..
                        }) => {
                            play_stop.store(true, Ordering::Relaxed);
                            let dur = duration_secs.lock().map(|g| *g).unwrap_or(240.0);
                            let total_ms = (dur * 1000.0) as u64;
                            let cur_ms = position_ms.load(Ordering::Relaxed);
                            let target_ms = (cur_ms as i64 + delta_secs * 1000)
                                .clamp(0, total_ms as i64) as u64;
                            position_ms.store(target_ms, Ordering::Relaxed);

                            let paused = Arc::new(AtomicBool::new(!is_playing));
                            let muted = Arc::new(AtomicBool::new(is_muted));
                            let new_play_stop = Arc::new(AtomicBool::new(false));
                            spawn_software_playback_workers(
                                video_buf.clone(),
                                audio_buf.clone(),
                                duration_secs.clone(),
                                position_ms.clone(),
                                target_ms,
                                audio_only,
                                paused.clone(),
                                muted.clone(),
                                new_play_stop.clone(),
                                ui_weak.clone(),
                                pip_weak.clone(),
                                pip_open.clone(),
                            );
                            active = Some(ActivePlayback::Software {
                                video_buf,
                                audio_buf,
                                duration_secs,
                                position_ms,
                                paused,
                                muted,
                                load_stop,
                                play_stop: new_play_stop,
                                proxy_ids,
                            });
                        }
                        None => {}
                    },
                    PlayerCommand::SeekRatio(ratio) => match active.take() {
                        #[cfg(target_os = "windows")]
                        Some(ActivePlayback::MediaFoundation { handles, proxy_ids }) => {
                            let dur = handles.duration_secs.lock().map(|g| *g).unwrap_or(240.0);
                            let total_ms = (dur * 1000.0) as u64;
                            let target_ms = ((ratio.clamp(0.0, 1.0)) * total_ms as f64) as u64;
                            handles.request_seek(target_ms);
                            active = Some(ActivePlayback::MediaFoundation { handles, proxy_ids });
                        }
                        Some(ActivePlayback::Software {
                            video_buf,
                            audio_buf,
                            duration_secs,
                            position_ms,
                            load_stop,
                            play_stop,
                            proxy_ids,
                            ..
                        }) => {
                            play_stop.store(true, Ordering::Relaxed);
                            let dur = duration_secs.lock().map(|g| *g).unwrap_or(240.0);
                            let total_ms = (dur * 1000.0) as u64;
                            let target_ms = ((ratio.clamp(0.0, 1.0)) * total_ms as f64) as u64;
                            position_ms.store(target_ms, Ordering::Relaxed);

                            let paused = Arc::new(AtomicBool::new(!is_playing));
                            let muted = Arc::new(AtomicBool::new(is_muted));
                            let new_play_stop = Arc::new(AtomicBool::new(false));
                            spawn_software_playback_workers(
                                video_buf.clone(),
                                audio_buf.clone(),
                                duration_secs.clone(),
                                position_ms.clone(),
                                target_ms,
                                audio_only,
                                paused.clone(),
                                muted.clone(),
                                new_play_stop.clone(),
                                ui_weak.clone(),
                                pip_weak.clone(),
                                pip_open.clone(),
                            );
                            active = Some(ActivePlayback::Software {
                                video_buf,
                                audio_buf,
                                duration_secs,
                                position_ms,
                                paused,
                                muted,
                                load_stop,
                                play_stop: new_play_stop,
                                proxy_ids,
                            });
                        }
                        None => {}
                    },
                }
            }
        });

        tx
    }
}

fn is_http_url(s: &str) -> bool {
    s.starts_with("http://") || s.starts_with("https://")
}

#[allow(clippy::too_many_arguments)]
fn start_software_session(
    rt_loader: &Arc<Runtime>,
    http: &Client,
    video_url: Option<String>,
    audio_url: Option<String>,
    video_len: Option<u64>,
    audio_len: Option<u64>,
    user_agent: String,
    is_muted: bool,
    audio_only: bool,
    proxy_ids: Vec<u64>,
    ui_weak: &Weak<AppWindow>,
    pip_weak: &Weak<PipWindow>,
    pip_open: &Arc<AtomicBool>,
) -> Option<ActivePlayback> {
    let paused = Arc::new(AtomicBool::new(false));
    let muted = Arc::new(AtomicBool::new(is_muted));
    let load_stop = Arc::new(AtomicBool::new(false));
    let play_stop = Arc::new(AtomicBool::new(false));
    let duration_secs = Arc::new(Mutex::new(240.0f64));
    let position_ms = Arc::new(AtomicU64::new(0));

    let video_buf = video_url.as_ref().map(|v_url| {
        let buf = GrowingMediaBuffer::new();
        spawn_media_loader(
            rt_loader,
            http.clone(),
            v_url.clone(),
            video_len,
            user_agent.clone(),
            buf.clone(),
            load_stop.clone(),
        );
        buf
    });

    let audio_buf = match (audio_url.as_ref(), &video_buf) {
        (Some(a_url), _) => {
            let buf = GrowingMediaBuffer::new();
            spawn_media_loader(
                rt_loader,
                http.clone(),
                a_url.clone(),
                audio_len,
                user_agent,
                buf.clone(),
                load_stop.clone(),
            );
            buf
        }
        (None, Some(v_buf)) => v_buf.clone(),
        (None, None) => {
            set_ui_status(ui_weak, "No playable stream URL returned by YouTube.");
            return None;
        }
    };

    spawn_software_playback_workers(
        video_buf.clone(),
        audio_buf.clone(),
        duration_secs.clone(),
        position_ms.clone(),
        0,
        audio_only,
        paused.clone(),
        muted.clone(),
        play_stop.clone(),
        ui_weak.clone(),
        pip_weak.clone(),
        pip_open.clone(),
    );

    Some(ActivePlayback::Software {
        video_buf,
        audio_buf,
        duration_secs,
        position_ms,
        paused,
        muted,
        load_stop,
        play_stop,
        proxy_ids,
    })
}

fn set_ui_status(ui_weak: &Weak<AppWindow>, msg: &str) {
    let ui_c = ui_weak.clone();
    let owned = msg.to_string();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(app) = ui_c.upgrade() {
            app.set_player_status(SharedString::from(owned.as_str()));
        }
    });
}

fn parse_content_range_total(header_val: &str) -> Option<u64> {
    header_val.rsplit('/').next()?.trim().parse::<u64>().ok()
}

fn build_range_url(base: &str, start: u64, end: u64) -> String {
    let sep = if base.contains('?') { '&' } else { '?' };
    format!("{base}{sep}range={start}-{end}")
}

fn spawn_media_loader(
    rt: &Arc<Runtime>,
    http: Client,
    source: String,
    known_len: Option<u64>,
    user_agent: String,
    buf: Arc<GrowingMediaBuffer>,
    stop: Arc<AtomicBool>,
) {
    if let Some(len) = known_len {
        if len > 0 {
            buf.set_total_len(len);
        }
    }
    if !is_http_url(&source) {
        rt.spawn(async move {
            match tokio::fs::read(&source).await {
                Ok(bytes) if !bytes.is_empty() => {
                    buf.set_total_len(bytes.len() as u64);
                    buf.append(&bytes);
                    buf.mark_eof();
                }
                Ok(_) => buf.mark_failed("Offline file is empty — please re-download.".to_string()),
                Err(err) => buf.mark_failed(format!("Offline file read failed: {err}")),
            }
        });
        return;
    }

    let (jump_tx, mut jump_rx) = mpsc::unbounded_channel::<(u64, u64)>();
    buf.attach_jump_sender(jump_tx);

    let jump_http = http.clone();
    let jump_source = source.clone();
    let jump_ua = user_agent.clone();
    let jump_buf = buf.clone();
    let jump_stop = stop.clone();

    rt.spawn(async move {
        let is_googlevideo = jump_source.contains("googlevideo.com");
        let mut active_task: Option<tokio::task::JoinHandle<()>> = None;

        while let Some((gen_id, start_offset)) = jump_rx.recv().await {
            if jump_stop.load(Ordering::Relaxed) {
                break;
            }
            if let Some(prev) = active_task.take() {
                prev.abort();
            }

            let h = jump_http.clone();
            let src = jump_source.clone();
            let ua = jump_ua.clone();
            let b = jump_buf.clone();
            let st = jump_stop.clone();

            active_task = Some(tokio::spawn(async move {
                const JUMP_CHUNK: u64 = 4_194_304;
                let mut cur = start_offset;
                let mut staging = Vec::with_capacity(65_536);

                while !st.load(Ordering::Relaxed) {
                    let total_opt = b.byte_len();
                    if let Some(total) = total_opt {
                        if cur >= total {
                            break;
                        }
                    }

                    let end = match total_opt {
                        Some(total) if total > 0 => (cur + JUMP_CHUNK - 1).min(total - 1),
                        _ => cur + JUMP_CHUNK - 1,
                    };

                    let mut req = if is_googlevideo {
                        h.get(build_range_url(&src, cur, end))
                    } else {
                        h.get(&src).header("Range", format!("bytes={cur}-{end}"))
                    };
                    if !ua.is_empty() {
                        req = req.header("User-Agent", &ua);
                    }

                    let Ok(resp) = req.send().await else {
                        tokio::time::sleep(Duration::from_millis(200)).await;
                        continue;
                    };

                    let status = resp.status();
                    if !status.is_success() && status.as_u16() != 206 {
                        break;
                    }

                    let mut stream = resp.bytes_stream();
                    let mut got: u64 = 0;
                    staging.clear();

                    while let Some(item) = stream.next().await {
                        if st.load(Ordering::Relaxed) {
                            return;
                        }
                        match item {
                            Ok(bytes) if !bytes.is_empty() => {
                                got += bytes.len() as u64;
                                staging.extend_from_slice(&bytes);
                                let flush_at = if got < 256 * 1024 { 8_192 } else { 65_536 };
                                if staging.len() >= flush_at {
                                    b.append_jump(gen_id, &staging);
                                    staging.clear();
                                }
                            }
                            Ok(_) => {}
                            Err(_) => break,
                        }
                    }

                    if !staging.is_empty() {
                        b.append_jump(gen_id, &staging);
                        staging.clear();
                    }

                    cur += got;
                    if got == 0 {
                        break;
                    }
                }

                b.mark_jump_eof(gen_id);
            }));
        }
        if let Some(prev) = active_task.take() {
            prev.abort();
        }
    });

    rt.spawn(async move {
        let is_googlevideo = source.contains("googlevideo.com");
        const STREAM_CHUNK: u64 = 4_194_304;

        let mut offset: u64 = 0;
        let mut total_size: Option<u64> = known_len.filter(|&l| l > 0);
        let mut staging: Vec<u8> = Vec::with_capacity(131_072);
        let mut retries: u32 = 0;
        let mut prefer_plain = !is_googlevideo;

        while !stop.load(Ordering::Relaxed) {
            if let Some(total) = total_size {
                if offset >= total && total > 0 {
                    break;
                }
            }

            let using_plain_get = prefer_plain && offset == 0;
            let expected_chunk_len: Option<u64> = if using_plain_get {
                None
            } else {
                let end = match total_size {
                    Some(total) if total > 0 => (offset + STREAM_CHUNK - 1).min(total - 1),
                    _ => offset + STREAM_CHUNK - 1,
                };
                Some(end - offset + 1)
            };

            let mut req = if using_plain_get {
                http.get(&source)
            } else if is_googlevideo {
                let end = offset + expected_chunk_len.unwrap_or(STREAM_CHUNK) - 1;
                http.get(build_range_url(&source, offset, end))
            } else {
                let end = offset + expected_chunk_len.unwrap_or(STREAM_CHUNK) - 1;
                http.get(&source)
                    .header("Range", format!("bytes={offset}-{end}"))
            };

            if !user_agent.is_empty() {
                req = req.header("User-Agent", &user_agent);
            }

            let resp = match req.send().await {
                Ok(r) => r,
                Err(err) => {
                    retries += 1;
                    if offset == 0 && retries >= 3 {
                        buf.mark_failed(format!("Network error: {err}"));
                        return;
                    }
                    if retries >= 5 {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(250)).await;
                    continue;
                }
            };

            let status = resp.status();
            if !status.is_success() && status.as_u16() != 206 {
                if offset == 0 && is_googlevideo && !prefer_plain {
                    prefer_plain = true;
                    continue;
                }
                if offset == 0 {
                    buf.mark_failed(format!("Stream rejected (HTTP {})", status.as_u16()));
                    return;
                }
                break;
            }

            retries = 0;

            if let Some(cr) = resp
                .headers()
                .get("content-range")
                .and_then(|v| v.to_str().ok())
                .and_then(parse_content_range_total)
            {
                total_size = Some(cr);
                buf.set_total_len(cr);
            } else if using_plain_get {
                if let Some(cl) = resp.content_length() {
                    total_size = Some(cl);
                    buf.set_total_len(cl);
                }
            }

            let mut stream = resp.bytes_stream();
            let mut got_this_req: u64 = 0;
            let mut stream_err = false;
            staging.clear();

            while let Some(item) = stream.next().await {
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                match item {
                    Ok(bytes) => {
                        if !bytes.is_empty() {
                            got_this_req += bytes.len() as u64;
                            staging.extend_from_slice(&bytes);
                            let flush_limit = if offset + got_this_req < 512 * 1024 {
                                8_192
                            } else {
                                65_536
                            };
                            if staging.len() >= flush_limit {
                                buf.append(&staging);
                                staging.clear();
                            }
                        }
                    }
                    Err(_) => {
                        stream_err = true;
                        break;
                    }
                }
            }

            if !staging.is_empty() {
                buf.append(&staging);
                staging.clear();
            }

            offset += got_this_req;

            if got_this_req == 0 {
                break;
            }
            if let Some(total) = total_size {
                if offset >= total {
                    break;
                }
            } else if using_plain_get && !stream_err {
                buf.set_total_len(offset);
                break;
            } else if !stream_err {
                if let Some(exp) = expected_chunk_len {
                    if got_this_req < exp {
                        buf.set_total_len(offset);
                        break;
                    }
                }
            }
        }

        buf.mark_eof();
    });
}

#[allow(clippy::too_many_arguments)]
fn spawn_software_playback_workers(
    video_buf_opt: Option<Arc<GrowingMediaBuffer>>,
    audio_buf: Arc<GrowingMediaBuffer>,
    duration_shared: Arc<Mutex<f64>>,
    position_shared: Arc<AtomicU64>,
    start_ms: u64,
    audio_only: bool,
    paused: Arc<AtomicBool>,
    muted: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    ui_weak: Weak<AppWindow>,
    pip_weak: Weak<PipWindow>,
    pip_open: Arc<AtomicBool>,
) {
    let audio_clock_ms = Arc::new(AtomicU64::new(start_ms));
    let audio_clock_active = Arc::new(AtomicBool::new(false));

    let _audio = spawn_audio_thread(
        audio_buf,
        start_ms / 1000,
        audio_clock_ms.clone(),
        audio_clock_active.clone(),
        paused.clone(),
        muted,
        stop.clone(),
    );

    if audio_only || video_buf_opt.is_none() {
        set_ui_status(&ui_weak, "Audio-only playback active");
        let clk_stop = stop;
        let clk_ms = audio_clock_ms;
        let clk_pos = position_shared;
        let clk_dur = duration_shared;
        let clk_ui = ui_weak;
        std::thread::spawn(move || {
            let mut last_sec = u64::MAX;
            while !clk_stop.load(Ordering::Relaxed) {
                let ms = clk_ms.load(Ordering::Relaxed);
                clk_pos.store(ms, Ordering::Relaxed);
                let sec = ms / 1000;
                if sec != last_sec {
                    last_sec = sec;
                    let total_secs = clk_dur.lock().map(|g| *g).unwrap_or(240.0).max(1.0);
                    let progress = (ms as f64 / (total_secs * 1000.0)).clamp(0.0, 1.0) as f32;
                    let time_str = format!("{}:{:02}", sec / 60, sec % 60);
                    let ui_c = clk_ui.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(app) = ui_c.upgrade() {
                            app.set_playback_progress(progress);
                            app.set_current_time_text(SharedString::from(time_str.as_str()));
                        }
                    });
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        });
        return;
    }

    let Some(video_buf) = video_buf_opt else {
        return;
    };

    let (frame_tx, frame_rx) = sync_channel::<ReadyFrame>(6);

    // Frame Presenter Thread (presents strictly in PTS order locked to WASAPI audio clock)
    let pres_paused = paused.clone();
    let pres_stop = stop.clone();
    let pres_audio_clock = audio_clock_ms.clone();
    let pres_audio_active = audio_clock_active.clone();
    let pres_pos = position_shared;
    let pres_ui = ui_weak.clone();
    let pres_pip = pip_weak;
    let pres_pip_open = pip_open;

    std::thread::spawn(move || {
        let _timer_guard = HighResTimerGuard::enable();
        let frame_pending = Arc::new(AtomicBool::new(false));
        let mut wall_origin = Instant::now();
        let mut paused_accum = Duration::ZERO;
        let mut base_pts: Option<u64> = None;
        let mut last_displayed_sec: u64 = u64::MAX;
        let mut consecutive_drops: u32 = 0;

        'frames: while let Ok(frame) = frame_rx.recv() {
            if pres_stop.load(Ordering::Relaxed) {
                break;
            }

            if pres_paused.load(Ordering::Relaxed) {
                let pause_start = Instant::now();
                while pres_paused.load(Ordering::Relaxed) && !pres_stop.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(8));
                }
                paused_accum += pause_start.elapsed();
                if pres_stop.load(Ordering::Relaxed) {
                    break;
                }
            }

            let anchor_pts = match base_pts {
                Some(b) => b,
                None => {
                    wall_origin = Instant::now();
                    paused_accum = Duration::ZERO;
                    set_ui_status(&pres_ui, "");
                    base_pts = Some(frame.pts_ms);
                    frame.pts_ms
                }
            };

            loop {
                if pres_stop.load(Ordering::Relaxed) {
                    return;
                }
                if pres_paused.load(Ordering::Relaxed) {
                    let pause_start = Instant::now();
                    while pres_paused.load(Ordering::Relaxed) && !pres_stop.load(Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_millis(8));
                    }
                    paused_accum += pause_start.elapsed();
                    continue;
                }

                let now_ms = if pres_audio_active.load(Ordering::Relaxed) {
                    pres_audio_clock.load(Ordering::Relaxed)
                } else {
                    anchor_pts
                        + wall_origin
                            .elapsed()
                            .saturating_sub(paused_accum)
                            .as_millis() as u64
                };

                if frame.pts_ms <= now_ms {
                    if now_ms.saturating_sub(frame.pts_ms) > 110
                        && consecutive_drops < 2
                        && last_displayed_sec != u64::MAX
                    {
                        consecutive_drops += 1;
                        continue 'frames;
                    }
                    break;
                }

                let wait_ms = frame.pts_ms - now_ms;
                if wait_ms > 2000 {
                    wall_origin = Instant::now();
                    paused_accum = Duration::ZERO;
                    base_pts = Some(frame.pts_ms);
                    break;
                }
                let sleep_ms = if wait_ms > 8 {
                    (wait_ms - 3).min(12)
                } else {
                    wait_ms.min(2)
                };
                std::thread::sleep(Duration::from_millis(sleep_ms));
            }

            consecutive_drops = 0;
            pres_pos.store(frame.pts_ms, Ordering::Relaxed);

            if frame_pending
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
            {
                continue;
            }

            let elapsed_secs = frame.pts_ms / 1000;
            let time_text = if elapsed_secs != last_displayed_sec {
                last_displayed_sec = elapsed_secs;
                Some(format!("{}:{:02}", elapsed_secs / 60, elapsed_secs % 60))
            } else {
                None
            };
            let progress = (frame.pts_ms as f64 / frame.total_ms.max(1.0)).clamp(0.0, 1.0) as f32;
            let ui_c = pres_ui.clone();
            let pip_c = pres_pip.clone();
            let update_pip = pres_pip_open.load(Ordering::Relaxed);
            let pending_done = frame_pending.clone();
            let rgba_buf = frame.rgba;
            let ambient = frame.ambient;

            if slint::invoke_from_event_loop(move || {
                let img = Image::from_rgba8(rgba_buf);
                if let Some(app) = ui_c.upgrade() {
                    app.set_video_frame(img.clone());
                    app.set_playback_progress(progress);
                    if let Some(txt) = time_text {
                        app.set_current_time_text(SharedString::from(txt.as_str()));
                    }
                    if let Some((r, g, b)) = ambient {
                        app.set_ambient_color(slint::Color::from_rgb_u8(r, g, b));
                    }
                }
                if update_pip {
                    if let Some(pip) = pip_c.upgrade() {
                        pip.set_video_frame(img);
                    }
                }
                pending_done.store(false, Ordering::Release);
            })
            .is_err()
            {
                frame_pending.store(false, Ordering::Release);
            }
        }
    });

    // Software H.264 Decode + PTS B-Frame Reorder Buffer Worker Thread
    std::thread::spawn(move || {
        let parse_deadline = Instant::now() + Duration::from_secs(14);
        let mut track_opt: Option<Mp4VideoTrack> = None;

        while Instant::now() < parse_deadline && !stop.load(Ordering::Relaxed) {
            video_buf.wait_for_at_least(32 * 1024, &stop, Duration::from_millis(80));
            if let Some(Ok(parsed)) = video_buf.with_bytes(Mp4VideoTrack::parse) {
                if !parsed.samples.is_empty() || video_buf.is_finished() {
                    track_opt = Some(parsed);
                    break;
                }
            }
            if video_buf.is_finished() {
                if let Some(Ok(parsed)) = video_buf.with_bytes(Mp4VideoTrack::parse) {
                    track_opt = Some(parsed);
                }
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }

        let Some(mut track) = track_opt else {
            if !stop.load(Ordering::Relaxed) {
                let err = video_buf
                    .error_message()
                    .unwrap_or_else(|| "Could not parse H.264 MP4 stream.".to_string());
                set_ui_status(&ui_weak, &err);
            }
            return;
        };

        let parsed_dur = track.duration_secs.max(1.0);
        if let Ok(mut d) = duration_shared.lock() {
            *d = parsed_dur;
        }
        let dur_secs_u64 = parsed_dur as u64;
        let dur_label = format!("{}:{:02}", dur_secs_u64 / 60, dur_secs_u64 % 60);
        let ui_dur = ui_weak.clone();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(app) = ui_dur.upgrade() {
                if app.get_duration_text().is_empty() || app.get_duration_text().as_str() == "0:00"
                {
                    app.set_duration_text(SharedString::from(dur_label.as_str()));
                }
            }
        });

        let mut decoder = H264Decoder::new();
        let start_idx = track.find_keyframe_index_for_ms(start_ms);
        let mut idx = start_idx;
        let mut decoded_count: u64 = 0;

        // 8-frame PTS reorder window fixes B-frame backward/forward time jumps in software fallback
        const REORDER_DEPTH: usize = 8;
        let mut reorder_buf: Vec<ReadyFrame> = Vec::with_capacity(REORDER_DEPTH + 1);

        if let Some(first_sample) = track.samples.get(start_idx) {
            video_buf.ensure_offset_accessible(first_sample.offset as u64);
        }

        loop {
            if stop.load(Ordering::Relaxed) {
                break;
            }

            if paused.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(20));
                continue;
            }

            if idx >= track.samples.len() {
                if track.is_fragmented && !video_buf.is_finished() {
                    let added = video_buf
                        .with_bytes(|b| track.parse_new_fragments(b))
                        .unwrap_or(0);
                    if added > 0 {
                        if let Ok(mut d) = duration_shared.lock() {
                            *d = track.duration_secs.max(1.0);
                        }
                        continue;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                    continue;
                } else {
                    break;
                }
            }

            let sample = track.samples[idx].clone();
            let include_headers = sample.is_keyframe || idx == start_idx;
            idx += 1;

            let Some(raw_sample) = video_buf.read_exact_slice(
                sample.offset,
                sample.size,
                &stop,
                Duration::from_secs(12),
            ) else {
                if video_buf.is_finished() {
                    break;
                }
                continue;
            };

            let Some(au) = track.extract_annex_b_from_raw(&raw_sample, include_headers) else {
                continue;
            };

            if let Ok(Some(frame)) = decoder.decode(&au) {
                decoded_count += 1;

                let rgba = i420_to_rgba8_buffer(
                    frame.width as usize,
                    frame.height as usize,
                    &frame.y,
                    &frame.u,
                    &frame.v,
                );

                let ambient = if decoded_count == 1 || decoded_count % 24 == 0 {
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

                reorder_buf.push(ReadyFrame {
                    rgba,
                    pts_ms: sample.pts_ms,
                    total_ms: (track.duration_secs * 1000.0).max(1.0),
                    ambient,
                });

                if reorder_buf.len() >= REORDER_DEPTH {
                    if let Some((min_i, _)) =
                        reorder_buf.iter().enumerate().min_by_key(|(_, f)| f.pts_ms)
                    {
                        let next_frame = reorder_buf.remove(min_i);
                        if frame_tx.send(next_frame).is_err() {
                            break;
                        }
                    }
                }
            }
        }

        // Flush remaining reordered frames in strictly increasing PTS order
        reorder_buf.sort_by_key(|f| f.pts_ms);
        for f in reorder_buf {
            if stop.load(Ordering::Relaxed) || frame_tx.send(f).is_err() {
                break;
            }
        }

        if decoded_count == 0 && !stop.load(Ordering::Relaxed) {
            set_ui_status(
                &ui_weak,
                "Video stream ended or uses an unsupported H.264 profile.",
            );
        }
    });
}
