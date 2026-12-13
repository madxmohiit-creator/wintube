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

use crate::player::audio::spawn_audio_thread;
use crate::player::mp4_demux::Mp4VideoTrack;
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
        user_agent: String,
        title: String,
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

/// Thread-safe seekable streaming byte buffer:
/// - Streams continuously from byte 0 into `data` (fast initial start, keeps `moov` always resident)
/// - Supports instant HTTP byte-range jumps (`request_jump`) into a sparse `JumpWindow`
///   so seeking to minute 17:05 of a 34-minute video starts in <0.5s instead of downloading 60 MB.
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

    /// Requests an instant sparse HTTP byte-range fetch at `offset` if that offset is far past `data`.
    pub fn ensure_offset_accessible(&self, offset: u64) {
        let mut to_send: Option<(u64, u64)> = None;
        if let Ok(mut g) = self.inner.lock() {
            let head_len = g.data.len() as u64;
            // Already buffered or arriving imminently in head stream
            if offset <= head_len.saturating_add(512 * 1024) || g.eof {
                return;
            }
            // Already buffered inside active/finished jump window, or arriving imminently in it
            if let Some(jw) = &g.jump {
                let jend = jw.start.saturating_add(jw.data.len() as u64);
                if offset >= jw.start
                    && (offset < jend || (!jw.eof && offset <= jend.saturating_add(1024 * 1024)))
                {
                    return;
                }
            }
            // Start 128 KB earlier so nearby muxed audio & video chunks share one single jump stream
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

    /// Reads an exact `[offset .. offset + size]` slice from either the continuous head buffer
    /// or an active sparse jump window, triggering an instant HTTP range jump if needed.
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

/// `Read + Seek + MediaSource` adapter over `GrowingMediaBuffer` for streaming & instant-seek Symphonia AAC audio.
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

struct ActiveSession {
    video_buf: Option<Arc<GrowingMediaBuffer>>,
    audio_buf: Arc<GrowingMediaBuffer>,
    duration_secs: Arc<Mutex<f64>>,
    position_ms: Arc<AtomicU64>,
    paused: Arc<AtomicBool>,
    muted: Arc<AtomicBool>,
    load_stop: Arc<AtomicBool>,
    play_stop: Arc<AtomicBool>,
}

struct ReadyFrame {
    rgba: SharedPixelBuffer<Rgba8Pixel>,
    dts_ms: u64,
    total_ms: f64,
    ambient: Option<(u8, u8, u8)>,
}

/// 100% standalone pure-Rust native media engine:
/// - Continuous plain GET streaming (zero Range-header HTTP 403s) + YouTube `&range=` instant seek jumps
/// - Pipelined 2-thread H.264 decode + 1ms Windows high-res frame pacing locked to WASAPI audio clock
/// - Zero WebView, zero iframe, zero FFmpeg/mpv/yt-dlp, zero embed restrictions
pub struct VideoEngine;

impl VideoEngine {
    pub fn spawn(
        rt: Arc<Runtime>,
        ui_weak: Weak<AppWindow>,
        pip_weak: Weak<PipWindow>,
        pip_open: Arc<AtomicBool>,
    ) -> UnboundedSender<PlayerCommand> {
        let (tx, mut rx) = mpsc::unbounded_channel::<PlayerCommand>();
        let http = Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .pool_max_idle_per_host(8)
            .tcp_nodelay(true)
            .build()
            .unwrap_or_else(|_| Client::new());

        let rt_loader = rt.clone();

        rt.spawn(async move {
            let mut is_playing = false;
            let mut is_muted = false;
            let mut audio_only = false;
            let mut active: Option<ActiveSession> = None;

            while let Some(cmd) = rx.recv().await {
                match cmd {
                    PlayerCommand::Stop => {
                        if let Some(prev) = active.take() {
                            prev.play_stop.store(true, Ordering::Relaxed);
                            prev.load_stop.store(true, Ordering::Relaxed);
                        }
                        is_playing = false;
                    }
                    PlayerCommand::LoadSource {
                        video_url,
                        audio_url,
                        user_agent,
                        title,
                    } => {
                        if let Some(prev) = active.take() {
                            prev.play_stop.store(true, Ordering::Relaxed);
                            prev.load_stop.store(true, Ordering::Relaxed);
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
                                    "Starting stream..."
                                }));
                            }
                            if let Some(pip) = pip_c.upgrade() {
                                pip.set_video_title(SharedString::from(t_clone.as_str()));
                                pip.set_is_playing(true);
                            }
                        });

                        let paused = Arc::new(AtomicBool::new(false));
                        let muted = Arc::new(AtomicBool::new(is_muted));
                        let load_stop = Arc::new(AtomicBool::new(false));
                        let play_stop = Arc::new(AtomicBool::new(false));
                        let duration_secs = Arc::new(Mutex::new(240.0f64));
                        let position_ms = Arc::new(AtomicU64::new(0));

                        let video_buf = video_url.as_ref().map(|v_url| {
                            let buf = GrowingMediaBuffer::new();
                            spawn_media_loader(
                                &rt_loader,
                                http.clone(),
                                v_url.clone(),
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
                                    &rt_loader,
                                    http.clone(),
                                    a_url.clone(),
                                    user_agent.clone(),
                                    buf.clone(),
                                    load_stop.clone(),
                                );
                                buf
                            }
                            (None, Some(v_buf)) => v_buf.clone(),
                            (None, None) => {
                                set_ui_status(&ui_weak, "No playable stream URL returned by YouTube.");
                                continue;
                            }
                        };

                        spawn_playback_workers(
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

                        active = Some(ActiveSession {
                            video_buf,
                            audio_buf,
                            duration_secs,
                            position_ms,
                            paused,
                            muted,
                            load_stop,
                            play_stop,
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
                            prev.play_stop.store(true, Ordering::Relaxed);
                            let resume_ms = prev.position_ms.load(Ordering::Relaxed);
                            let paused = Arc::new(AtomicBool::new(!is_playing));
                            let muted = Arc::new(AtomicBool::new(is_muted));
                            let play_stop = Arc::new(AtomicBool::new(false));
                            spawn_playback_workers(
                                prev.video_buf.clone(),
                                prev.audio_buf.clone(),
                                prev.duration_secs.clone(),
                                prev.position_ms.clone(),
                                resume_ms,
                                audio_only,
                                paused.clone(),
                                muted.clone(),
                                play_stop.clone(),
                                ui_weak.clone(),
                                pip_weak.clone(),
                                pip_open.clone(),
                            );
                            active = Some(ActiveSession {
                                video_buf: prev.video_buf,
                                audio_buf: prev.audio_buf,
                                duration_secs: prev.duration_secs,
                                position_ms: prev.position_ms,
                                paused,
                                muted,
                                load_stop: prev.load_stop,
                                play_stop,
                            });
                        }
                    }
                    PlayerCommand::SeekRelative(delta_secs) => {
                        if let Some(prev) = active.take() {
                            prev.play_stop.store(true, Ordering::Relaxed);
                            let dur = prev.duration_secs.lock().map(|g| *g).unwrap_or(240.0);
                            let total_ms = (dur * 1000.0) as u64;
                            let cur_ms = prev.position_ms.load(Ordering::Relaxed);
                            let target_ms = (cur_ms as i64 + delta_secs * 1000)
                                .clamp(0, total_ms as i64) as u64;
                            prev.position_ms.store(target_ms, Ordering::Relaxed);

                            let paused = Arc::new(AtomicBool::new(!is_playing));
                            let muted = Arc::new(AtomicBool::new(is_muted));
                            let play_stop = Arc::new(AtomicBool::new(false));

                            spawn_playback_workers(
                                prev.video_buf.clone(),
                                prev.audio_buf.clone(),
                                prev.duration_secs.clone(),
                                prev.position_ms.clone(),
                                target_ms,
                                audio_only,
                                paused.clone(),
                                muted.clone(),
                                play_stop.clone(),
                                ui_weak.clone(),
                                pip_weak.clone(),
                                pip_open.clone(),
                            );

                            active = Some(ActiveSession {
                                video_buf: prev.video_buf,
                                audio_buf: prev.audio_buf,
                                duration_secs: prev.duration_secs,
                                position_ms: prev.position_ms,
                                paused,
                                muted,
                                load_stop: prev.load_stop,
                                play_stop,
                            });
                        }
                    }
                    PlayerCommand::SeekRatio(ratio) => {
                        if let Some(prev) = active.take() {
                            prev.play_stop.store(true, Ordering::Relaxed);
                            let dur = prev.duration_secs.lock().map(|g| *g).unwrap_or(240.0);
                            let total_ms = (dur * 1000.0) as u64;
                            let target_ms = ((ratio.clamp(0.0, 1.0)) * total_ms as f64) as u64;
                            prev.position_ms.store(target_ms, Ordering::Relaxed);

                            let paused = Arc::new(AtomicBool::new(!is_playing));
                            let muted = Arc::new(AtomicBool::new(is_muted));
                            let play_stop = Arc::new(AtomicBool::new(false));

                            spawn_playback_workers(
                                prev.video_buf.clone(),
                                prev.audio_buf.clone(),
                                prev.duration_secs.clone(),
                                prev.position_ms.clone(),
                                target_ms,
                                audio_only,
                                paused.clone(),
                                muted.clone(),
                                play_stop.clone(),
                                ui_weak.clone(),
                                pip_weak.clone(),
                                pip_open.clone(),
                            );

                            active = Some(ActiveSession {
                                video_buf: prev.video_buf,
                                audio_buf: prev.audio_buf,
                                duration_secs: prev.duration_secs,
                                position_ms: prev.position_ms,
                                paused,
                                muted,
                                load_stop: prev.load_stop,
                                play_stop,
                            });
                        }
                    }
                }
            }
        });

        tx
    }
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

/// Spawns:
/// 1. Primary continuous stream loader (plain GET from byte 0 -> zero Range-header 403s, fast startup,
///    automatic `&range=` continuation if TCP closes mid-video).
/// 2. On-demand sparse seek jump loader (`&range={jump_offset}-{end}`) so seeking to any minute starts in <0.5s.
fn spawn_media_loader(
    rt: &Arc<Runtime>,
    http: Client,
    source: String,
    user_agent: String,
    buf: Arc<GrowingMediaBuffer>,
    stop: Arc<AtomicBool>,
) {
    if !source.starts_with("http://") && !source.starts_with("https://") {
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

    // Spawn sparse seek jump task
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
                const JUMP_CHUNK: u64 = 6_291_456;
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

    // Primary stream loader: single continuous plain GET first (avoids Range-header HTTP 403),
    // automatically resuming via YouTube `&range=` query parameter if the stream disconnects early.
    rt.spawn(async move {
        let is_googlevideo = source.contains("googlevideo.com");
        const RESUME_CHUNK: u64 = 8_388_608;

        let mut offset: u64 = 0;
        let mut total_size: Option<u64> = None;
        let mut staging: Vec<u8> = Vec::with_capacity(131_072);
        let mut retries: u32 = 0;

        while !stop.load(Ordering::Relaxed) {
            if let Some(total) = total_size {
                if offset >= total && total > 0 {
                    break;
                }
            }

            // Offset 0: plain continuous GET (zero Range header -> fastest startup + zero 403).
            // Offset > 0 (resume after TCP drop): native `&range=` query param on googlevideo.com.
            let using_plain_get = offset == 0;
            let mut req = if using_plain_get {
                http.get(&source)
            } else if is_googlevideo {
                let end = match total_size {
                    Some(total) if total > 0 => (offset + RESUME_CHUNK - 1).min(total - 1),
                    _ => offset + RESUME_CHUNK - 1,
                };
                http.get(build_range_url(&source, offset, end))
            } else {
                let end = match total_size {
                    Some(total) if total > 0 => (offset + RESUME_CHUNK - 1).min(total - 1),
                    _ => offset + RESUME_CHUNK - 1,
                };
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
                    if offset == 0 && retries >= 2 {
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
                // If plain GET failed at offset 0 on googlevideo, retry once with native `&range=`
                if offset == 0 && is_googlevideo && retries == 0 {
                    retries += 1;
                    let ranged = build_range_url(&source, 0, RESUME_CHUNK - 1);
                    let mut r2 = http.get(&ranged);
                    if !user_agent.is_empty() {
                        r2 = r2.header("User-Agent", &user_agent);
                    }
                    if let Ok(resp2) = r2.send().await {
                        if resp2.status().is_success() || resp2.status().as_u16() == 206 {
                            let mut st2 = resp2.bytes_stream();
                            let mut got2: u64 = 0;
                            staging.clear();
                            while let Some(item) = st2.next().await {
                                if stop.load(Ordering::Relaxed) {
                                    return;
                                }
                                if let Ok(bytes) = item {
                                    if !bytes.is_empty() {
                                        got2 += bytes.len() as u64;
                                        staging.extend_from_slice(&bytes);
                                        if staging.len() >= 16_384 {
                                            buf.append(&staging);
                                            staging.clear();
                                        }
                                    }
                                } else {
                                    break;
                                }
                            }
                            if !staging.is_empty() {
                                buf.append(&staging);
                                staging.clear();
                            }
                            offset += got2;
                            if got2 > 0 {
                                continue;
                            }
                        }
                    }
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
                            // Flush every 8 KB during initial 512 KB so playback starts almost instantly!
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
                    Err(_) => break,
                }
            }

            if !staging.is_empty() {
                buf.append(&staging);
                staging.clear();
            }

            offset += got_this_req;

            // If we got all bytes (or unknown total and plain GET finished cleanly), we're done
            if got_this_req == 0 {
                break;
            }
            if let Some(total) = total_size {
                if offset >= total {
                    break;
                }
            } else if using_plain_get {
                break;
            }
        }

        buf.mark_eof();
    });
}

#[allow(clippy::too_many_arguments)]
fn spawn_playback_workers(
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

    // 1. Standalone pure-Rust streaming AAC/MP4 audio thread (publishes sample-accurate WASAPI clock)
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

    // 2. Bounded 5-frame decoded RGBA jitter buffer decoupling H.264 decode spikes from frame presentation
    let (frame_tx, frame_rx) = sync_channel::<ReadyFrame>(5);

    // 2a. Frame Presenter Thread: 1ms Windows timer precision + WASAPI clock lock + UI backpressure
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
        let mut base_dts: Option<u64> = None;
        let mut last_displayed_sec: u64 = u64::MAX;

        'frames: while let Ok(frame) = frame_rx.recv() {
            if pres_stop.load(Ordering::Relaxed) {
                break;
            }

            if pres_paused.load(Ordering::Relaxed) {
                let pause_start = Instant::now();
                while pres_paused.load(Ordering::Relaxed) && !pres_stop.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(12));
                }
                paused_accum += pause_start.elapsed();
                if pres_stop.load(Ordering::Relaxed) {
                    break;
                }
            }

            let anchor_dts = match base_dts {
                Some(b) => b,
                None => {
                    wall_origin = Instant::now();
                    paused_accum = Duration::ZERO;
                    set_ui_status(&pres_ui, "");
                    base_dts = Some(frame.dts_ms);
                    frame.dts_ms
                }
            };

            // Pace smoothly to WASAPI audio clock once active, or high-res wall clock otherwise
            loop {
                if pres_stop.load(Ordering::Relaxed) {
                    return;
                }
                if pres_paused.load(Ordering::Relaxed) {
                    let pause_start = Instant::now();
                    while pres_paused.load(Ordering::Relaxed) && !pres_stop.load(Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_millis(12));
                    }
                    paused_accum += pause_start.elapsed();
                    continue;
                }

                let now_ms = if pres_audio_active.load(Ordering::Relaxed) {
                    pres_audio_clock.load(Ordering::Relaxed)
                } else {
                    anchor_dts + wall_origin.elapsed().saturating_sub(paused_accum).as_millis() as u64
                };

                if frame.dts_ms <= now_ms {
                    if now_ms.saturating_sub(frame.dts_ms) > 70 && last_displayed_sec != u64::MAX {
                        continue 'frames;
                    }
                    break;
                }

                let wait_ms = frame.dts_ms - now_ms;
                if wait_ms > 2000 {
                    wall_origin = Instant::now();
                    paused_accum = Duration::ZERO;
                    base_dts = Some(frame.dts_ms);
                    break;
                }
                let sleep_ms = wait_ms.min(12);
                std::thread::sleep(Duration::from_millis(sleep_ms));
            }

            pres_pos.store(frame.dts_ms, Ordering::Relaxed);

            if frame_pending
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
            {
                continue;
            }

            let elapsed_secs = frame.dts_ms / 1000;
            let time_text = if elapsed_secs != last_displayed_sec {
                last_displayed_sec = elapsed_secs;
                Some(format!("{}:{:02}", elapsed_secs / 60, elapsed_secs % 60))
            } else {
                None
            };
            let progress = (frame.dts_ms as f64 / frame.total_ms.max(1.0)).clamp(0.0, 1.0) as f32;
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

    // 2b. H.264 Decode + Fast YUV->RGBA Worker Thread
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

        // If seeking far ahead into a progressive MP4, immediately prefetch the jump window!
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

            // Read sample transparently from either the continuous head buffer OR an instant sparse jump window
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

                if decoded_count > 1 && audio_clock_active.load(Ordering::Relaxed) {
                    let audio_now = audio_clock_ms.load(Ordering::Relaxed);
                    if sample.dts_ms + 50 < audio_now {
                        continue;
                    }
                }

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

                let ready = ReadyFrame {
                    rgba,
                    dts_ms: sample.dts_ms,
                    total_ms: (track.duration_secs * 1000.0).max(1.0),
                    ambient,
                };

                if frame_tx.send(ready).is_err() {
                    break;
                }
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
