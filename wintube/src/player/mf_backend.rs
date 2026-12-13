#![cfg(target_os = "windows")]

use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::mpsc::sync_channel;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use slint::{Image, Rgba8Pixel, SharedPixelBuffer, SharedString, Weak};
use windows::core::{Interface, GUID, PCWSTR, PROPVARIANT};
use windows::Win32::Foundation::BOOL;
use windows::Win32::Media::MediaFoundation::{
    IMF2DBuffer, IMFAttributes, IMFMediaBuffer, IMFMediaType, IMFSample, IMFSourceReader,
    MFAudioFormat_Float, MFCreateAttributes, MFCreateMediaType, MFCreateSourceReaderFromURL,
    MFMediaType_Audio, MFMediaType_Video, MFShutdown, MFStartup, MFVideoFormat_NV12,
    MFVideoFormat_RGB32, MFSTARTUP_FULL, MF_LOW_LATENCY, MF_MT_AUDIO_NUM_CHANNELS,
    MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE,
    MF_MT_SUBTYPE, MF_PD_DURATION, MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS,
    MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED, MF_SOURCE_READERF_ENDOFSTREAM,
    MF_SOURCE_READERF_STREAMTICK, MF_SOURCE_READER_ALL_STREAMS,
    MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, MF_SOURCE_READER_FIRST_AUDIO_STREAM,
    MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_SOURCE_READER_MEDIASOURCE, MF_VERSION,
};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

use crate::player::audio::{adapt_pcm, open_wasapi_output};
use crate::{AppWindow, PipWindow};

#[link(name = "winmm")]
extern "system" {
    fn timeBeginPeriod(uPeriod: u32) -> u32;
    fn timeEndPeriod(uPeriod: u32) -> u32;
}

struct HighResTimerGuard;

impl HighResTimerGuard {
    fn enable() -> Self {
        unsafe {
            timeBeginPeriod(1);
        }
        Self
    }
}

impl Drop for HighResTimerGuard {
    fn drop(&mut self) {
        unsafe {
            timeEndPeriod(1);
        }
    }
}

struct ComMfGuard {
    com_initialized: bool,
    mf_started: bool,
}

impl ComMfGuard {
    fn init() -> Result<Self> {
        let com_hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let com_initialized = com_hr.is_ok();
        unsafe {
            MFStartup(MF_VERSION, MFSTARTUP_FULL)
                .map_err(|e| anyhow!("MFStartup failed: {e}"))?;
        }
        Ok(Self {
            com_initialized,
            mf_started: true,
        })
    }
}

impl Drop for ComMfGuard {
    fn drop(&mut self) {
        unsafe {
            if self.mf_started {
                let _ = MFShutdown();
            }
            if self.com_initialized {
                CoUninitialize();
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum VideoPixelMode {
    Rgb32,
    Nv12,
}

struct MfReadyFrame {
    rgba: SharedPixelBuffer<Rgba8Pixel>,
    pts_ms: u64,
    total_ms: f64,
    seek_gen: u64,
    ambient: Option<(u8, u8, u8)>,
}

pub struct MfSessionHandles {
    pub duration_secs: Arc<Mutex<f64>>,
    pub position_ms: Arc<AtomicU64>,
    pub paused: Arc<AtomicBool>,
    pub muted: Arc<AtomicBool>,
    pub audio_only: Arc<AtomicBool>,
    pub stop: Arc<AtomicBool>,
    pub video_seek_ms: Arc<AtomicI64>,
    pub audio_seek_ms: Arc<AtomicI64>,
    pub seek_gen: Arc<AtomicU64>,
}

impl MfSessionHandles {
    pub fn request_seek(&self, target_ms: u64) {
        self.seek_gen.fetch_add(1, Ordering::AcqRel);
        self.position_ms.store(target_ms, Ordering::Relaxed);
        self.video_seek_ms.store(target_ms as i64, Ordering::Release);
        self.audio_seek_ms.store(target_ms as i64, Ordering::Release);
    }
}

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn create_source_reader(url_or_path: &str, enable_video_processing: bool) -> Result<IMFSourceReader> {
    unsafe {
        let mut attrs_opt: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut attrs_opt, 4)
            .map_err(|e| anyhow!("MFCreateAttributes failed: {e}"))?;
        let attrs = attrs_opt.ok_or_else(|| anyhow!("MFCreateAttributes returned null"))?;

        // Enable DXVA2/D3D11VA hardware GPU MFT decoders
        let _ = attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1);
        let _ = attrs.SetUINT32(&MF_LOW_LATENCY, 1);
        if enable_video_processing {
            // Enables hardware/MFT NV12 -> RGB32 color space conversion right inside Media Foundation
            let _ = attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1);
        }

        let wide = to_wide_null(url_or_path);
        MFCreateSourceReaderFromURL(PCWSTR(wide.as_ptr()), &attrs)
            .map_err(|e| anyhow!("MFCreateSourceReaderFromURL failed: {e}"))
    }
}

fn query_reader_duration_secs(reader: &IMFSourceReader) -> Option<f64> {
    unsafe {
        let prop = reader
            .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
            .ok()?;
        let dur_100ns = i64::try_from(&prop)
            .ok()
            .or_else(|| u64::try_from(&prop).ok().map(|v| v as i64))?;
        if dur_100ns > 0 {
            Some(dur_100ns as f64 / 10_000_000.0)
        } else {
            None
        }
    }
}

fn query_video_geometry(reader: &IMFSourceReader, mode: VideoPixelMode) -> Result<(u32, u32, i32)> {
    unsafe {
        let mt: IMFMediaType =
            reader.GetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32)?;
        let frame_size = mt.GetUINT64(&MF_MT_FRAME_SIZE)?;
        let width = (frame_size >> 32) as u32;
        let height = (frame_size & 0xFFFF_FFFF) as u32;
        let fallback_stride = match mode {
            VideoPixelMode::Rgb32 => (width * 4) as i32,
            VideoPixelMode::Nv12 => width as i32,
        };
        let stride = mt
            .GetUINT32(&MF_MT_DEFAULT_STRIDE)
            .map(|v| v as i32)
            .unwrap_or(fallback_stride);
        if width == 0 || height == 0 {
            return Err(anyhow!("Invalid Media Foundation frame size {width}x{height}"));
        }
        Ok((width, height, stride))
    }
}

fn configure_video_output(reader: &IMFSourceReader) -> Result<VideoPixelMode> {
    unsafe {
        let video_idx = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, BOOL::from(false))?;
        reader.SetStreamSelection(video_idx, BOOL::from(true))?;

        // Primary path: hardware decode + MF video processor -> 32-bit RGB32 (BGRA)
        let rgb_type = MFCreateMediaType()?;
        rgb_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        rgb_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
        if reader
            .SetCurrentMediaType(video_idx, None, &rgb_type)
            .is_ok()
        {
            return Ok(VideoPixelMode::Rgb32);
        }

        // Fallback path for exotic GPU drivers: hardware NV12 output
        let nv12_type = MFCreateMediaType()?;
        nv12_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        nv12_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
        reader.SetCurrentMediaType(video_idx, None, &nv12_type)?;
        Ok(VideoPixelMode::Nv12)
    }
}

fn configure_audio_output(reader: &IMFSourceReader) -> Result<(u32, usize)> {
    unsafe {
        let audio_idx = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, BOOL::from(false))?;
        reader.SetStreamSelection(audio_idx, BOOL::from(true))?;

        let pcm_type = MFCreateMediaType()?;
        pcm_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        pcm_type.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)?;
        reader.SetCurrentMediaType(audio_idx, None, &pcm_type)?;

        let actual = reader.GetCurrentMediaType(audio_idx)?;
        let sample_rate = actual
            .GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)
            .unwrap_or(48_000);
        let channels = actual
            .GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)
            .unwrap_or(2) as usize;
        Ok((sample_rate.max(8_000), channels.max(1)))
    }
}

/// Converts a Media Foundation RGB32 (BGRA, top-down or bottom-up) scanline layout to Slint RGBA8.
unsafe fn bgra_rows_to_rgba(
    scanline0: *const u8,
    pitch: isize,
    width: u32,
    height: u32,
) -> SharedPixelBuffer<Rgba8Pixel> {
    let mut out = SharedPixelBuffer::<Rgba8Pixel>::new(width, height);
    let dst = out.make_mut_bytes();
    let w = width as usize;
    let h = height as usize;

    for y in 0..h {
        let row_ptr = scanline0.offset(y as isize * pitch);
        let src_row = std::slice::from_raw_parts(row_ptr, w * 4);
        let dst_row = &mut dst[y * w * 4..(y + 1) * w * 4];
        for (dp, sp) in dst_row.chunks_exact_mut(4).zip(src_row.chunks_exact(4)) {
            dp[0] = sp[2]; // R
            dp[1] = sp[1]; // G
            dp[2] = sp[0]; // B
            dp[3] = 255;   // A
        }
    }
    out
}

/// Converts an NV12 Media Foundation buffer (Y plane + interleaved UV plane) using BT.709 integer math.
fn nv12_to_rgba(data: &[u8], stride: usize, width: u32, height: u32) -> SharedPixelBuffer<Rgba8Pixel> {
    let w = width as usize;
    let h = height as usize;
    let mut out = SharedPixelBuffer::<Rgba8Pixel>::new(width, height);
    let dst = out.make_mut_bytes();
    let uv_offset = stride * h;

    for y in 0..h {
        let y_row_off = y * stride;
        let uv_row_off = uv_offset + (y / 2) * stride;
        if y_row_off + w > data.len() || uv_row_off + (w & !1) > data.len() {
            break;
        }
        let dst_row = &mut dst[y * w * 4..(y + 1) * w * 4];
        for x in 0..w {
            let yv = data[y_row_off + x] as i32 - 16;
            let uv_idx = uv_row_off + (x & !1);
            let u = data[uv_idx] as i32 - 128;
            let v = data.get(uv_idx + 1).copied().unwrap_or(128) as i32 - 128;

            let c = 298 * yv.max(0);
            let r = ((c + 459 * v + 128) >> 8).clamp(0, 255) as u8;
            let g = ((c - 55 * u - 136 * v + 128) >> 8).clamp(0, 255) as u8;
            let b = ((c + 541 * u + 128) >> 8).clamp(0, 255) as u8;

            let di = x * 4;
            dst_row[di] = r;
            dst_row[di + 1] = g;
            dst_row[di + 2] = b;
            dst_row[di + 3] = 255;
        }
    }
    out
}

fn sample_ambient_from_rgba(buf: &SharedPixelBuffer<Rgba8Pixel>) -> (u8, u8, u8) {
    let bytes = buf.as_bytes();
    if bytes.len() < 16 {
        return (56, 189, 248);
    }
    let pixel_count = bytes.len() / 4;
    let step = (pixel_count / 64).max(1);
    let mut r_sum: u64 = 0;
    let mut g_sum: u64 = 0;
    let mut b_sum: u64 = 0;
    let mut count: u64 = 0;

    let mut idx = 0;
    while idx < pixel_count {
        let base = idx * 4;
        r_sum += bytes[base] as u64;
        g_sum += bytes[base + 1] as u64;
        b_sum += bytes[base + 2] as u64;
        count += 1;
        idx += step;
    }

    if count == 0 {
        return (56, 189, 248);
    }
    (
        ((r_sum / count) as u8).max(24),
        ((g_sum / count) as u8).max(28),
        ((b_sum / count) as u8).max(38),
    )
}

fn extract_video_frame(
    sample: &IMFSample,
    mode: VideoPixelMode,
    width: u32,
    height: u32,
    default_stride: i32,
) -> Result<SharedPixelBuffer<Rgba8Pixel>> {
    unsafe {
        let buf: IMFMediaBuffer = sample.ConvertToContiguousBuffer()?;

        if mode == VideoPixelMode::Rgb32 {
            // Prefer IMF2DBuffer::Lock2D — gives exact top-row pointer & hardware-aligned signed pitch
            if let Ok(buf2d) = buf.cast::<IMF2DBuffer>() {
                let mut scanline0: *mut u8 = std::ptr::null_mut();
                let mut pitch: i32 = 0;
                if buf2d.Lock2D(&mut scanline0, &mut pitch).is_ok() {
                    let result = if !scanline0.is_null() && pitch != 0 {
                        Ok(bgra_rows_to_rgba(scanline0, pitch as isize, width, height))
                    } else {
                        Err(anyhow!("Null Lock2D scanline"))
                    };
                    let _ = buf2d.Unlock2D();
                    return result;
                }
            }
        }

        let mut ptr: *mut u8 = std::ptr::null_mut();
        let mut max_len: u32 = 0;
        let mut cur_len: u32 = 0;
        buf.Lock(&mut ptr, Some(&mut max_len), Some(&mut cur_len))?;

        let frame_res = if ptr.is_null() || cur_len == 0 {
            Err(anyhow!("Empty Media Foundation buffer"))
        } else {
            match mode {
                VideoPixelMode::Rgb32 => {
                    let abs_stride = default_stride.unsigned_abs().max(width * 4) as usize;
                    let needed = abs_stride * (height as usize);
                    if (cur_len as usize) < needed {
                        Err(anyhow!("Short RGB32 buffer"))
                    } else if default_stride < 0 {
                        // Bottom-up DIB layout: top row starts at the last scanline
                        let top_ptr = ptr.add((height as usize - 1) * abs_stride);
                        Ok(bgra_rows_to_rgba(
                            top_ptr,
                            -(abs_stride as isize),
                            width,
                            height,
                        ))
                    } else {
                        Ok(bgra_rows_to_rgba(ptr, abs_stride as isize, width, height))
                    }
                }
                VideoPixelMode::Nv12 => {
                    let abs_stride = default_stride.unsigned_abs().max(width) as usize;
                    let slice = std::slice::from_raw_parts(ptr, cur_len as usize);
                    Ok(nv12_to_rgba(slice, abs_stride, width, height))
                }
            }
        };

        let _ = buf.Unlock();
        frame_res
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

/// Spawns the hardware-accelerated Windows Media Foundation playback pipeline:
/// - Dedicated GPU video `IMFSourceReader` thread (native DXVA2/D3D11VA decode + native B-frame PTS ordering)
/// - Dedicated audio `IMFSourceReader` thread (native AAC/MP4 float PCM -> CPAL WASAPI)
/// - 1ms Windows high-res presenter thread locked tightly to the WASAPI audio clock
#[allow(clippy::too_many_arguments)]
pub fn spawn_mf_playback(
    video_source: Option<String>,
    audio_source: Option<String>,
    initial_audio_only: bool,
    initial_muted: bool,
    ui_weak: Weak<AppWindow>,
    pip_weak: Weak<PipWindow>,
    pip_open: Arc<AtomicBool>,
    on_video_failed: Arc<dyn Fn(String) + Send + Sync + 'static>,
) -> MfSessionHandles {
    let duration_secs = Arc::new(Mutex::new(240.0f64));
    let position_ms = Arc::new(AtomicU64::new(0));
    let paused = Arc::new(AtomicBool::new(false));
    let muted = Arc::new(AtomicBool::new(initial_muted));
    let audio_only = Arc::new(AtomicBool::new(initial_audio_only));
    let stop = Arc::new(AtomicBool::new(false));
    let video_seek_ms = Arc::new(AtomicI64::new(-1));
    let audio_seek_ms = Arc::new(AtomicI64::new(-1));
    let seek_gen = Arc::new(AtomicU64::new(0));

    let audio_clock_ms = Arc::new(AtomicU64::new(0));
    let audio_clock_active = Arc::new(AtomicBool::new(false));

    // 1. Audio Media Foundation Reader Thread (uses separate audio URL for DASH, or muxed video URL)
    let resolved_audio_src = audio_source.or_else(|| video_source.clone());
    if let Some(aud_src) = resolved_audio_src {
        let a_dur = duration_secs.clone();
        let a_pos = position_ms.clone();
        let a_paused = paused.clone();
        let a_muted = muted.clone();
        let a_only = audio_only.clone();
        let a_stop = stop.clone();
        let a_seek = audio_seek_ms.clone();
        let a_clk = audio_clock_ms.clone();
        let a_clk_active = audio_clock_active.clone();
        let a_ui = ui_weak.clone();
        let has_video = video_source.is_some();

        std::thread::spawn(move || {
            let _ = run_mf_audio_thread(
                aud_src,
                a_dur,
                a_pos,
                a_paused,
                a_muted,
                a_only,
                has_video,
                a_stop,
                a_seek,
                a_clk,
                a_clk_active,
                a_ui,
            );
        });
    }

    // 2. Video GPU Media Foundation Reader Thread + High-Res Presenter Thread
    if let Some(vid_src) = video_source {
        let (frame_tx, frame_rx) = sync_channel::<MfReadyFrame>(6);

        // 2a. 1ms Precision Presenter Thread locked to WASAPI audio clock
        let pres_paused = paused.clone();
        let pres_audio_only = audio_only.clone();
        let pres_stop = stop.clone();
        let pres_audio_clock = audio_clock_ms.clone();
        let pres_audio_active = audio_clock_active.clone();
        let pres_pos = position_ms.clone();
        let pres_seek_gen = seek_gen.clone();
        let pres_ui = ui_weak.clone();
        let pres_pip = pip_weak;
        let pres_pip_open = pip_open;

        std::thread::spawn(move || {
            let _timer_guard = HighResTimerGuard::enable();
            let frame_pending = Arc::new(AtomicBool::new(false));
            let mut wall_origin = Instant::now();
            let mut paused_accum = Duration::ZERO;
            let mut base_pts: Option<u64> = None;
            let mut last_gen: u64 = 0;
            let mut last_displayed_sec: u64 = u64::MAX;
            let mut consecutive_drops: u32 = 0;

            'frames: while let Ok(frame) = frame_rx.recv() {
                if pres_stop.load(Ordering::Relaxed) {
                    break;
                }

                // Discard stale frames queued before the latest seek
                let cur_gen = pres_seek_gen.load(Ordering::Acquire);
                if frame.seek_gen < cur_gen {
                    continue;
                }
                if frame.seek_gen != last_gen {
                    last_gen = frame.seek_gen;
                    base_pts = None;
                    consecutive_drops = 0;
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

                // Tightly pace presentation to WASAPI audio clock (or 1ms wall clock while audio starts)
                loop {
                    if pres_stop.load(Ordering::Relaxed) {
                        return;
                    }
                    if pres_seek_gen.load(Ordering::Acquire) != frame.seek_gen {
                        continue 'frames;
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
                        // Only skip a late frame if significantly behind AND never drop more than 2 in a row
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
                    if wait_ms > 2_500 {
                        // Large timestamp jump (e.g. seek completed before audio clock settled)
                        wall_origin = Instant::now();
                        paused_accum = Duration::ZERO;
                        base_pts = Some(frame.pts_ms);
                        break;
                    }

                    let sleep_ms = if wait_ms > 10 {
                        (wait_ms - 4).min(12)
                    } else {
                        wait_ms.min(2)
                    };
                    std::thread::sleep(Duration::from_millis(sleep_ms));
                }

                consecutive_drops = 0;
                pres_pos.store(frame.pts_ms, Ordering::Relaxed);

                if pres_audio_only.load(Ordering::Relaxed) {
                    // Still update timeline scrubber in audio-only mode
                    let elapsed_secs = frame.pts_ms / 1000;
                    if elapsed_secs != last_displayed_sec {
                        last_displayed_sec = elapsed_secs;
                        let time_str = format!("{}:{:02}", elapsed_secs / 60, elapsed_secs % 60);
                        let progress =
                            (frame.pts_ms as f64 / frame.total_ms.max(1.0)).clamp(0.0, 1.0) as f32;
                        let ui_c = pres_ui.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(app) = ui_c.upgrade() {
                                app.set_playback_progress(progress);
                                app.set_current_time_text(SharedString::from(time_str.as_str()));
                            }
                        });
                    }
                    continue;
                }

                // UI backpressure: don't pile up frames on Slint's event queue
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
                let progress =
                    (frame.pts_ms as f64 / frame.total_ms.max(1.0)).clamp(0.0, 1.0) as f32;
                let ui_c = pres_ui.clone();
                let pip_c = pres_pip.clone();
                let update_pip = pres_pip_open.load(Ordering::Relaxed);
                let pending_flag = frame_pending.clone();
                let rgba = frame.rgba;
                let ambient = frame.ambient;

                let _ = slint::invoke_from_event_loop(move || {
                    let img = Image::from_rgba8(rgba);
                    if let Some(app) = ui_c.upgrade() {
                        app.set_video_frame(img.clone());
                        app.set_playback_progress(progress);
                        if let Some(ts) = time_text {
                            app.set_current_time_text(SharedString::from(ts.as_str()));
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
                    pending_flag.store(false, Ordering::Release);
                });
            }
        });

        // 2b. Video Media Foundation GPU Decode Thread
        let v_dur = duration_secs.clone();
        let v_paused = paused.clone();
        let v_stop = stop.clone();
        let v_seek = video_seek_ms.clone();
        let v_seek_gen = seek_gen.clone();
        let v_ui = ui_weak.clone();

        std::thread::spawn(move || {
            if let Err(err) = run_mf_video_thread(
                vid_src,
                v_dur,
                v_paused,
                v_stop.clone(),
                v_seek,
                v_seek_gen,
                frame_tx,
                v_ui,
            ) {
                if !v_stop.load(Ordering::Relaxed) {
                    on_video_failed(err.to_string());
                }
            }
        });
    }

    MfSessionHandles {
        duration_secs,
        position_ms,
        paused,
        muted,
        audio_only,
        stop,
        video_seek_ms,
        audio_seek_ms,
        seek_gen,
    }
}

#[allow(clippy::too_many_arguments)]
fn run_mf_video_thread(
    url_or_path: String,
    duration_shared: Arc<Mutex<f64>>,
    paused: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    pending_seek_ms: Arc<AtomicI64>,
    seek_gen: Arc<AtomicU64>,
    frame_tx: std::sync::mpsc::SyncSender<MfReadyFrame>,
    ui_weak: Weak<AppWindow>,
) -> Result<()> {
    let _guard = ComMfGuard::init()?;

    let reader = create_source_reader(&url_or_path, true)?;
    let mode = configure_video_output(&reader)?;
    let (mut width, mut height, mut stride) = query_video_geometry(&reader, mode)?;

    let total_secs = query_reader_duration_secs(&reader).unwrap_or(240.0).max(1.0);
    if let Ok(mut d) = duration_shared.lock() {
        *d = total_secs;
    }
    let dur_fmt = format!("{}:{:02}", (total_secs as u64) / 60, (total_secs as u64) % 60);
    let ui_dur = ui_weak.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(app) = ui_dur.upgrade() {
            app.set_duration_text(SharedString::from(dur_fmt.as_str()));
        }
    });

    let total_ms = total_secs * 1000.0;
    let video_idx = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
    let mut frame_counter: u64 = 0;
    let mut skip_until_ms: Option<u64> = None;

    while !stop.load(Ordering::Relaxed) {
        // Check for instant native Media Foundation seek
        let req_seek = pending_seek_ms.swap(-1, Ordering::AcqRel);
        if req_seek >= 0 {
            let target_ms = req_seek as u64;
            let target_100ns = (target_ms as i64).saturating_mul(10_000);
            unsafe {
                let _ = reader.Flush(video_idx);
                let _ = reader.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(target_100ns));
            }
            skip_until_ms = if target_ms > 200 {
                Some(target_ms.saturating_sub(80))
            } else {
                None
            };
        }

        if paused.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(12));
            continue;
        }

        let mut actual_idx: u32 = 0;
        let mut flags: u32 = 0;
        let mut ts_100ns: i64 = 0;
        let mut sample_opt: Option<IMFSample> = None;

        let read_res = unsafe {
            reader.ReadSample(
                video_idx,
                0,
                Some(&mut actual_idx),
                Some(&mut flags),
                Some(&mut ts_100ns),
                Some(&mut sample_opt),
            )
        };

        if let Err(err) = read_res {
            if frame_counter == 0 {
                return Err(anyhow!("Media Foundation ReadSample failed: {err}"));
            }
            break;
        }

        if (flags & (MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32)) != 0 {
            if let Ok((w, h, s)) = query_video_geometry(&reader, mode) {
                width = w;
                height = h;
                stride = s;
            }
        }

        if (flags & (MF_SOURCE_READERF_ENDOFSTREAM.0 as u32)) != 0 {
            break;
        }

        if (flags & (MF_SOURCE_READERF_STREAMTICK.0 as u32)) != 0 {
            continue;
        }

        let Some(sample) = sample_opt else {
            continue;
        };

        let pts_ms = (ts_100ns.max(0) / 10_000) as u64;

        // Skip pre-roll frames between keyframe and exact seek target
        if let Some(target_floor) = skip_until_ms {
            if pts_ms < target_floor {
                continue;
            }
            skip_until_ms = None;
        }

        let Ok(rgba) = extract_video_frame(&sample, mode, width, height, stride) else {
            continue;
        };

        frame_counter += 1;
        let ambient = if frame_counter % 6 == 1 {
            Some(sample_ambient_from_rgba(&rgba))
        } else {
            None
        };

        let ready = MfReadyFrame {
            rgba,
            pts_ms,
            total_ms,
            seek_gen: seek_gen.load(Ordering::Acquire),
            ambient,
        };

        if frame_tx.send(ready).is_err() {
            break;
        }
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn run_mf_audio_thread(
    url_or_path: String,
    duration_shared: Arc<Mutex<f64>>,
    position_shared: Arc<AtomicU64>,
    paused: Arc<AtomicBool>,
    muted: Arc<AtomicBool>,
    audio_only: Arc<AtomicBool>,
    has_video: bool,
    stop: Arc<AtomicBool>,
    pending_seek_ms: Arc<AtomicI64>,
    audio_clock_ms: Arc<AtomicU64>,
    audio_clock_active: Arc<AtomicBool>,
    ui_weak: Weak<AppWindow>,
) -> Result<()> {
    let _guard = ComMfGuard::init()?;

    let reader = create_source_reader(&url_or_path, false)?;
    let (mut src_rate, mut src_channels) = configure_audio_output(&reader)?;

    if !has_video {
        if let Some(dur) = query_reader_duration_secs(&reader) {
            if let Ok(mut d) = duration_shared.lock() {
                *d = dur.max(1.0);
            }
            let dur_fmt = format!("{}:{:02}", (dur as u64) / 60, (dur as u64) % 60);
            let ui_dur = ui_weak.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(app) = ui_dur.upgrade() {
                    app.set_duration_text(SharedString::from(dur_fmt.as_str()));
                    app.set_player_status(SharedString::from("Audio-only playback active"));
                }
            });
        }
    }

    let sink = open_wasapi_output(
        0,
        audio_clock_ms.clone(),
        audio_clock_active.clone(),
        paused.clone(),
        muted,
    )?;

    let audio_idx = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
    let mut adapted: Vec<f32> = Vec::with_capacity(8192);
    let mut skip_until_ms: Option<u64> = None;
    let mut last_ui_sec: u64 = u64::MAX;

    while !stop.load(Ordering::Relaxed) {
        let req_seek = pending_seek_ms.swap(-1, Ordering::AcqRel);
        if req_seek >= 0 {
            let target_ms = req_seek as u64;
            let target_100ns = (target_ms as i64).saturating_mul(10_000);
            sink.ring.clear();
            sink.played_samples.store(0, Ordering::Relaxed);
            sink.base_ms.store(target_ms, Ordering::Relaxed);
            audio_clock_ms.store(target_ms, Ordering::Relaxed);
            unsafe {
                let _ = reader.Flush(audio_idx);
                let _ = reader.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(target_100ns));
            }
            skip_until_ms = if target_ms > 200 {
                Some(target_ms.saturating_sub(40))
            } else {
                None
            };
        }

        if paused.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(12));
            continue;
        }

        let mut actual_idx: u32 = 0;
        let mut flags: u32 = 0;
        let mut ts_100ns: i64 = 0;
        let mut sample_opt: Option<IMFSample> = None;

        let read_res = unsafe {
            reader.ReadSample(
                audio_idx,
                0,
                Some(&mut actual_idx),
                Some(&mut flags),
                Some(&mut ts_100ns),
                Some(&mut sample_opt),
            )
        };
        if read_res.is_err() {
            break;
        }

        if (flags & (MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32)) != 0 {
            unsafe {
                if let Ok(mt) = reader.GetCurrentMediaType(audio_idx) {
                    src_rate = mt
                        .GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)
                        .unwrap_or(src_rate);
                    src_channels = mt
                        .GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)
                        .unwrap_or(src_channels as u32) as usize;
                }
            }
        }

        if (flags & (MF_SOURCE_READERF_ENDOFSTREAM.0 as u32)) != 0 {
            break;
        }

        let Some(sample) = sample_opt else {
            continue;
        };

        let pts_ms = (ts_100ns.max(0) / 10_000) as u64;
        if let Some(floor_ms) = skip_until_ms {
            if pts_ms < floor_ms {
                continue;
            }
            skip_until_ms = None;
            sink.played_samples.store(0, Ordering::Relaxed);
            sink.base_ms.store(pts_ms, Ordering::Relaxed);
            audio_clock_ms.store(pts_ms, Ordering::Relaxed);
        }

        unsafe {
            let Ok(buf) = sample.ConvertToContiguousBuffer() else {
                continue;
            };
            let mut ptr: *mut u8 = std::ptr::null_mut();
            let mut max_len: u32 = 0;
            let mut cur_len: u32 = 0;
            if buf.Lock(&mut ptr, Some(&mut max_len), Some(&mut cur_len)).is_ok() {
                if !ptr.is_null() && cur_len >= 4 {
                    let f32_count = (cur_len as usize) / 4;
                    let raw_bytes = std::slice::from_raw_parts(ptr, f32_count * 4);
                    // Safe unaligned f32 conversion (zero UB even if buffer isn't 4-byte aligned)
                    let mut pcm = Vec::with_capacity(f32_count);
                    for ch in raw_bytes.chunks_exact(4) {
                        pcm.push(f32::from_le_bytes([ch[0], ch[1], ch[2], ch[3]]));
                    }
                    adapt_pcm(
                        &pcm,
                        src_channels.max(1),
                        src_rate.max(8_000),
                        sink.dst_channels,
                        sink.dst_rate,
                        &mut adapted,
                    );
                    sink.ring.push_slice(&adapted, &stop);
                }
                let _ = buf.Unlock();
            }
        }

        // Update UI progress directly when playing audio-only without a video stream
        if !has_video || audio_only.load(Ordering::Relaxed) {
            let clk = audio_clock_ms.load(Ordering::Relaxed);
            position_shared.store(clk, Ordering::Relaxed);
            let sec = clk / 1000;
            if !has_video && sec != last_ui_sec {
                last_ui_sec = sec;
                let total_secs = duration_shared.lock().map(|g| *g).unwrap_or(240.0).max(1.0);
                let progress = (clk as f64 / (total_secs * 1000.0)).clamp(0.0, 1.0) as f32;
                let time_str = format!("{}:{:02}", sec / 60, sec % 60);
                let ui_c = ui_weak.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(app) = ui_c.upgrade() {
                        app.set_playback_progress(progress);
                        app.set_current_time_text(SharedString::from(time_str.as_str()));
                    }
                });
            }
        }
    }

    drop(sink);
    Ok(())
}
