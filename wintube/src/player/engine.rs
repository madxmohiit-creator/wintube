use std::io::{Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use reqwest::Client;
use rusty_h264::Decoder as H264Decoder;
use slint::{Image, SharedString, Weak};
use symphonia::core::io::MediaSource;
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
    Stop,
    TogglePlayPause,
    ToggleMute,
    ToggleAudioOnly,
    SeekRelative(i64),
    SeekRatio(f64),
}

struct GrowingInner {
    data: Vec<u8>,
    total_len: Option<u64>,
    eof: bool,
    failed: bool,
    error_msg: Option<String>,
}

/// Thread-safe growing byte buffer so playback begins after the first chunk arrives
/// while remaining byte ranges continue downloading in the background.
pub struct GrowingMediaBuffer {
    inner: Mutex<GrowingInner>,
    cv: Condvar,
}

impl GrowingMediaBuffer {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(GrowingInner {
                data: Vec::new(),
                total_len: None,
                eof: false,
                failed: false,
                error_msg: None,
            }),
            cv: Condvar::new(),
        })
    }

    pub fn set_total_len(&self, total: u64) {
        if let Ok(mut g) = self.inner.lock() {
            g.total_len = Some(total);
            self.cv.notify_all();
        }
    }

    pub fn append(&self, chunk: &[u8]) {
        if let Ok(mut g) = self.inner.lock() {
            g.data.extend_from_slice(chunk);
            self.cv.notify_all();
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
            let wait_for = (deadline - now).min(Duration::from_millis(40));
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

    pub fn wait_for_range(
        &self,
        end_offset: usize,
        stop: &AtomicBool,
        max_wait: Duration,
    ) -> bool {
        let deadline = Instant::now() + max_wait;
        let Ok(mut g) = self.inner.lock() else {
            return false;
        };
        while g.data.len() < end_offset && !g.eof && !g.failed && !stop.load(Ordering::Relaxed) {
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let wait_for = (deadline - now).min(Duration::from_millis(40));
            let (guard, _) = match self.cv.wait_timeout(g, wait_for) {
                Ok(res) => res,
                Err(_) => return false,
            };
            g = guard;
        }
        g.data.len() >= end_offset && !stop.load(Ordering::Relaxed)
    }
}

/// `Read + Seek + MediaSource` adapter over `GrowingMediaBuffer` for streaming Symphonia AAC audio.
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
            if g.eof || g.failed {
                return Ok(0);
            }
            let (guard, _) = self
                .buf
                .cv
                .wait_timeout(g, Duration::from_millis(40))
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
    paused: Arc<AtomicBool>,
    muted: Arc<AtomicBool>,
    load_stop: Arc<AtomicBool>,
    play_stop: Arc<AtomicBool>,
}

/// 100% standalone pure-Rust native media engine:
/// - Streams progressive MP4 & fragmented DASH MP4 (fMP4) in chunks so playback starts in ~1 second
/// - Decodes H.264 video (rusty_h264) + AAC audio (Symphonia + CPAL WASAPI with automatic resampling)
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
            .connect_timeout(Duration::from_secs(10))
            .pool_max_idle_per_host(8)
            .build()
            .unwrap_or_else(|_| Client::new());

        let rt_loader = rt.clone();

        rt.spawn(async move {
            let mut is_playing = false;
            let mut is_muted = false;
            let mut audio_only = false;
            let mut position_ms: u64 = 0;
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
                                app.set_player_status(SharedString::from("Buffering stream..."));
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
                            0,
                            audio_only,
                            paused.clone(),
                            muted.clone(),
                            play_stop.clone(),
                            ui_weak.clone(),
                            pip_weak.clone(),
                        );

                        active = Some(ActiveSession {
                            video_buf,
                            audio_buf,
                            duration_secs,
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
                            let paused = Arc::new(AtomicBool::new(!is_playing));
                            let muted = Arc::new(AtomicBool::new(is_muted));
                            let play_stop = Arc::new(AtomicBool::new(false));
                            spawn_playback_workers(
                                prev.video_buf.clone(),
                                prev.audio_buf.clone(),
                                prev.duration_secs.clone(),
                                position_ms,
                                audio_only,
                                paused.clone(),
                                muted.clone(),
                                play_stop.clone(),
                                ui_weak.clone(),
                                pip_weak.clone(),
                            );
                            active = Some(ActiveSession {
                                video_buf: prev.video_buf,
                                audio_buf: prev.audio_buf,
                                duration_secs: prev.duration_secs,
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
                            position_ms = (position_ms as i64 + delta_secs * 1000)
                                .clamp(0, total_ms as i64) as u64;

                            let paused = Arc::new(AtomicBool::new(!is_playing));
                            let muted = Arc::new(AtomicBool::new(is_muted));
                            let play_stop = Arc::new(AtomicBool::new(false));

                            spawn_playback_workers(
                                prev.video_buf.clone(),
                                prev.audio_buf.clone(),
                                prev.duration_secs.clone(),
                                position_ms,
                                audio_only,
                                paused.clone(),
                                muted.clone(),
                                play_stop.clone(),
                                ui_weak.clone(),
                                pip_weak.clone(),
                            );

                            active = Some(ActiveSession {
                                video_buf: prev.video_buf,
                                audio_buf: prev.audio_buf,
                                duration_secs: prev.duration_secs,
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
                            position_ms = ((ratio.clamp(0.0, 1.0)) * total_ms as f64) as u64;

                            let paused = Arc::new(AtomicBool::new(!is_playing));
                            let muted = Arc::new(AtomicBool::new(is_muted));
                            let play_stop = Arc::new(AtomicBool::new(false));

                            spawn_playback_workers(
                                prev.video_buf.clone(),
                                prev.audio_buf.clone(),
                                prev.duration_secs.clone(),
                                position_ms,
                                audio_only,
                                paused.clone(),
                                muted.clone(),
                                play_stop.clone(),
                                ui_weak.clone(),
                                pip_weak.clone(),
                            );

                            active = Some(ActiveSession {
                                video_buf: prev.video_buf,
                                audio_buf: prev.audio_buf,
                                duration_secs: prev.duration_secs,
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

fn spawn_media_loader(
    rt: &Arc<Runtime>,
    http: Client,
    source: String,
    user_agent: String,
    buf: Arc<GrowingMediaBuffer>,
    stop: Arc<AtomicBool>,
) {
    rt.spawn(async move {
        if !source.starts_with("http://") && !source.starts_with("https://") {
            match tokio::fs::read(&source).await {
                Ok(bytes) => {
                    buf.set_total_len(bytes.len() as u64);
                    buf.append(&bytes);
                    buf.mark_eof();
                }
                Err(err) => buf.mark_failed(format!("Offline file read failed: {err}")),
            }
            return;
        }

        // First Range request (1.5 MB) lets playback begin in ~0.5–1.5s and reveals exact total size
        const FIRST_CHUNK: u64 = 1_572_864;
        const NEXT_CHUNK: u64 = 2_621_440;

        let mut offset: u64 = 0;
        let mut total_size: Option<u64> = None;

        while !stop.load(Ordering::Relaxed) {
            if let Some(total) = total_size {
                if offset >= total {
                    break;
                }
            }

            let chunk_len = if offset == 0 { FIRST_CHUNK } else { NEXT_CHUNK };
            let end = match total_size {
                Some(total) => (offset + chunk_len - 1).min(total.saturating_sub(1)),
                None => offset + chunk_len - 1,
            };

            let mut req = http
                .get(&source)
                .header("Range", format!("bytes={offset}-{end}"));
            if !user_agent.is_empty() {
                req = req.header("User-Agent", &user_agent);
            }

            let resp = match req.send().await {
                Ok(r) => r,
                Err(err) => {
                    if offset == 0 {
                        buf.mark_failed(format!("Network error: {err}"));
                        return;
                    }
                    tokio::time::sleep(Duration::from_millis(350)).await;
                    continue;
                }
            };

            let status = resp.status();
            if !status.is_success() && status.as_u16() != 206 {
                buf.mark_failed(format!("Stream rejected (HTTP {})", status.as_u16()));
                return;
            }

            if let Some(cr) = resp
                .headers()
                .get("content-range")
                .and_then(|v| v.to_str().ok())
                .and_then(parse_content_range_total)
            {
                total_size = Some(cr);
                buf.set_total_len(cr);
            } else if status.as_u16() == 200 {
                if let Some(cl) = resp.content_length() {
                    total_size = Some(cl);
                    buf.set_total_len(cl);
                }
            }

            let mut stream = resp.bytes_stream();
            let mut got_this_range: u64 = 0;
            while let Some(item) = stream.next().await {
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                match item {
                    Ok(bytes) => {
                        if !bytes.is_empty() {
                            got_this_range += bytes.len() as u64;
                            buf.append(&bytes);
                        }
                    }
                    Err(_) => break,
                }
            }

            offset += got_this_range;
            if status.as_u16() == 200 || got_this_range == 0 {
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
    start_ms: u64,
    audio_only: bool,
    paused: Arc<AtomicBool>,
    muted: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    ui_weak: Weak<AppWindow>,
    pip_weak: Weak<PipWindow>,
) {
    // 1. Standalone pure-Rust streaming AAC/MP4 audio output thread (Symphonia + CPAL WASAPI)
    let _audio = spawn_audio_thread(
        audio_buf,
        start_ms / 1000,
        paused.clone(),
        muted,
        stop.clone(),
    );

    if audio_only {
        set_ui_status(&ui_weak, "Audio-only playback active");
        return;
    }

    let Some(video_buf) = video_buf_opt else {
        return;
    };

    // 2. Standalone pure-Rust streaming H.264 video decoding & frame pacing thread (rusty_h264 + BT.709 YUV->RGB)
    std::thread::spawn(move || {
        // Wait for `moov` (and first `moof`+`mdat` for fMP4) to arrive
        let parse_deadline = Instant::now() + Duration::from_secs(14);
        let mut track_opt: Option<Mp4VideoTrack> = None;

        while Instant::now() < parse_deadline && !stop.load(Ordering::Relaxed) {
            video_buf.wait_for_at_least(96 * 1024, &stop, Duration::from_millis(200));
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
            std::thread::sleep(Duration::from_millis(50));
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

        if let Ok(mut d) = duration_shared.lock() {
            *d = track.duration_secs.max(1.0);
        }

        let mut decoder = H264Decoder::new();
        let start_idx = track.find_keyframe_index_for_ms(start_ms);
        let base_pts = track.samples.get(start_idx).map(|s| s.pts_ms).unwrap_or(0);
        let mut clock_origin = Instant::now();
        let mut paused_accum = Duration::ZERO;
        let mut first_frame_rendered = false;
        let mut idx = start_idx;

        loop {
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

            // If fragmented MP4 needs more `moof` fragments from the growing buffer, parse them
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
                    std::thread::sleep(Duration::from_millis(30));
                    continue;
                } else {
                    break;
                }
            }

            let sample = track.samples[idx].clone();
            let sample_end = sample.offset.saturating_add(sample.size);

            // Wait until the bytes for this sample have arrived in the growing buffer
            if !video_buf.wait_for_range(sample_end, &stop, Duration::from_secs(10)) {
                if video_buf.is_finished() {
                    break;
                }
                continue;
            }

            let au_opt = video_buf
                .with_bytes(|b| track.extract_annex_b_sample(b, idx, idx == start_idx))
                .flatten();
            idx += 1;

            let Some(au) = au_opt else {
                continue;
            };

            if let Ok(Some(frame)) = decoder.decode(&au) {
                if !first_frame_rendered {
                    first_frame_rendered = true;
                    clock_origin = Instant::now();
                    paused_accum = Duration::ZERO;
                    set_ui_status(&ui_weak, "");
                }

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

                let total_ms = (track.duration_secs * 1000.0).max(1.0);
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

        if !first_frame_rendered && !stop.load(Ordering::Relaxed) {
            set_ui_status(
                &ui_weak,
                "Video stream ended or uses an unsupported H.264 profile.",
            );
        }
    });
}
