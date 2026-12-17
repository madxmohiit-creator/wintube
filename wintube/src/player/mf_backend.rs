#![cfg(target_os = "windows")]

use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::mpsc::sync_channel;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use parking_lot::Mutex;
use slint::{Image, Rgba8Pixel, SharedPixelBuffer, SharedString, Weak};
use windows::core::{IUnknown, Interface, GUID, PCWSTR, PROPVARIANT};
use windows::Win32::Foundation::BOOL;
use windows::Win32::Media::MediaFoundation::{
    IMF2DBuffer, IMFAttributes, IMFMediaBuffer, IMFMediaType, IMFSample, IMFSourceReader,
    IMFTransform, MFAudioFormat_Float, MFCreateAttributes, MFCreateMediaType,
    MFCreateMemoryBuffer, MFCreateSample, MFCreateSourceReaderFromURL, MFMediaType_Audio,
    MFMediaType_Video, MFShutdown, MFStartup, MFVideoFormat_H264, MFVideoFormat_NV12,
    MFVideoFormat_RGB32, MFSTARTUP_FULL, MFT_MESSAGE_COMMAND_DRAIN, MFT_MESSAGE_COMMAND_FLUSH,
    MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_MESSAGE_NOTIFY_START_OF_STREAM,
    MFT_OUTPUT_DATA_BUFFER, MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND,
    MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_PD_DURATION,
    MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED, MF_SOURCE_READERF_ENDOFSTREAM,
    MF_SOURCE_READERF_STREAMTICK, MF_SOURCE_READER_ALL_STREAMS,
    MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, MF_SOURCE_READER_FIRST_AUDIO_STREAM,
    MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_SOURCE_READER_MEDIASOURCE, MF_VERSION,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};

use crate::player::audio::{adapt_pcm, open_wasapi_output};
use crate::player::mp4_demux::{
    FileByteSource, Mp4H264Demuxer, ProxyByteSource, RandomAccessSource,
};
use crate::player::proxy::RegisteredStream;
use crate::{AppWindow, PipWindow};

/// Built-in Microsoft H.264 Video Decoder MFT (`msmpeg2vdec.dll`, present on all Windows 10/11).
const CLSID_CMSH264_DECODER_MFT: GUID = GUID::from_u128(0x62ce7e72_4c71_4d20_b15d_452831a87d9d);
const HR_NEED_MORE_INPUT: i32 = 0xC00D_6D72u32 as i32;
const HR_STREAM_CHANGE: i32 = 0xC00D_6D61u32 as i32;
const HR_NOT_ACCEPTING: i32 = 0xC00D_36B5u32 as i32;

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
}

impl ComMfGuard {
    fn init() -> Result<Self> {
        let com_hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        unsafe {
            MFStartup(MF_VERSION, MFSTARTUP_FULL)
                .map_err(|e| anyhow!("MFStartup failed: {e}"))?;
        }
        Ok(Self {
            com_initialized: com_hr.is_ok(),
        })
    }
}

impl Drop for ComMfGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = MFShutdown();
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
    pub volume_bits: Arc<AtomicU32>,
    pub speed_bits: Arc<AtomicU32>,
    pub audio_only: Arc<AtomicBool>,
    pub eq_preset: Arc<AtomicU8>,
    pub loudness_norm: Arc<AtomicBool>,
    pub stop: Arc<AtomicBool>,
    pub eof: Arc<AtomicBool>,
    pub video_seek_ms: Arc<AtomicI64>,
    pub audio_seek_ms: Arc<AtomicI64>,
    pub seek_gen: Arc<AtomicU64>,
    pub spectrum_lo: Arc<AtomicU64>,
    pub spectrum_hi: Arc<AtomicU64>,
}

impl MfSessionHandles {
    pub fn request_seek(&self, target_ms: u64) {
        self.eof.store(false, Ordering::Relaxed);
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
        MFCreateAttributes(&mut attrs_opt, 2)
            .map_err(|e| anyhow!("MFCreateAttributes failed: {e}"))?;
        let attrs = attrs_opt.ok_or_else(|| anyhow!("MFCreateAttributes returned null"))?;

        if enable_video_processing {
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
        (dur_100ns > 0).then_some(dur_100ns as f64 / 10_000_000.0)
    }
}

fn query_video_geometry(reader: &IMFSourceReader, mode: VideoPixelMode) -> Result<(u32, u32, i32)> {
    unsafe {
        let mt: IMFMediaType =
            reader.GetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32)?;
        let frame_size = mt.GetUINT64(&MF_MT_FRAME_SIZE)?;
        let width = (frame_size >> 32) as u32;
        let height = (frame_size & 0xFFFF_FFFF) as u32;
        if width == 0 || height == 0 {
            return Err(anyhow!("Invalid frame size {width}x{height}"));
        }
        let fallback_stride = match mode {
            VideoPixelMode::Rgb32 => (width * 4) as i32,
            VideoPixelMode::Nv12 => width as i32,
        };
        let stride = mt
            .GetUINT32(&MF_MT_DEFAULT_STRIDE)
            .map(|v| v as i32)
            .unwrap_or(fallback_stride);
        Ok((width, height, stride))
    }
}

fn configure_video_output(reader: &IMFSourceReader, prefer_rgb32: bool) -> Result<VideoPixelMode> {
    unsafe {
        let video_idx = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, BOOL::from(false))?;
        reader.SetStreamSelection(video_idx, BOOL::from(true))?;

        if prefer_rgb32 {
            let rgb_type = MFCreateMediaType()?;
            rgb_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            rgb_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
            if reader.SetCurrentMediaType(video_idx, None, &rgb_type).is_ok() {
                return Ok(VideoPixelMode::Rgb32);
            }
        }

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
        let rate = actual
            .GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)
            .unwrap_or(48_000)
            .max(8_000);
        let ch = (actual.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS).unwrap_or(2) as usize).max(1);
        Ok((rate, ch))
    }
}

/// SIMD-auto-vectorizable word-level BGRA -> RGBA8 scanline copy.
unsafe fn bgra_rows_to_rgba(
    scanline0: *const u8,
    pitch: isize,
    width: u32,
    height: u32,
) -> SharedPixelBuffer<Rgba8Pixel> {
    let mut out = SharedPixelBuffer::<Rgba8Pixel>::new(width, height);
    let dst = out.make_mut_bytes();
    let row_bytes = (width as usize) * 4;

    for y in 0..(height as usize) {
        let src_row = std::slice::from_raw_parts(scanline0.offset(y as isize * pitch), row_bytes);
        let dst_row = &mut dst[y * row_bytes..(y + 1) * row_bytes];
        for (dp, sp) in dst_row.chunks_exact_mut(4).zip(src_row.chunks_exact(4)) {
            let px = u32::from_le_bytes([sp[0], sp[1], sp[2], sp[3]]);
            let swapped = ((px & 0x00FF_0000) >> 16)
                | (px & 0x0000_FF00)
                | ((px & 0x0000_00FF) << 16)
                | 0xFF00_0000;
            dp.copy_from_slice(&swapped.to_le_bytes());
        }
    }
    out
}

/// BT.709 integer NV12 -> RGBA8 with exact macroblock plane-height alignment.
fn nv12_to_rgba(
    data: &[u8],
    stride: usize,
    width: u32,
    height: u32,
    explicit_plane_h: Option<usize>,
) -> SharedPixelBuffer<Rgba8Pixel> {
    let w = width as usize;
    let h = height as usize;
    let mut out = SharedPixelBuffer::<Rgba8Pixel>::new(width, height);
    let dst = out.make_mut_bytes();

    let plane_h = if let Some(ph) = explicit_plane_h {
        if ph >= h && stride > 0 && stride * ph + stride * (h / 2) <= data.len() {
            ph
        } else {
            h
        }
    } else if stride > 0 {
        let inferred = (data.len() * 2) / (3 * stride);
        if inferred >= h && inferred <= h + 64 {
            inferred
        } else {
            h
        }
    } else {
        h
    };
    let uv_base = stride * plane_h;
    let uv_row_need = (w + 1) & !1;

    for y in 0..h {
        let y_off = y * stride;
        let uv_off = uv_base + (y / 2) * stride;
        if y_off + w > data.len() || uv_off + uv_row_need > data.len() {
            break;
        }
        let dst_row = &mut dst[y * w * 4..(y + 1) * w * 4];
        for x in 0..w {
            let yv = (data[y_off + x] as i32 - 16).max(0);
            let uv_idx = uv_off + (x & !1);
            let u = data[uv_idx] as i32 - 128;
            let v = data.get(uv_idx + 1).copied().unwrap_or(128) as i32 - 128;
            let c = 298 * yv;
            let di = x * 4;
            dst_row[di] = ((c + 459 * v + 128) >> 8).clamp(0, 255) as u8;
            dst_row[di + 1] = ((c - 55 * u - 136 * v + 128) >> 8).clamp(0, 255) as u8;
            dst_row[di + 2] = ((c + 541 * u + 128) >> 8).clamp(0, 255) as u8;
            dst_row[di + 3] = 255;
        }
    }
    out
}

fn sample_ambient_color(buf: &SharedPixelBuffer<Rgba8Pixel>) -> (u8, u8, u8) {
    let bytes = buf.as_bytes();
    let pixels = bytes.len() / 4;
    if pixels < 4 {
        return (56, 189, 248);
    }
    let step = (pixels / 64).max(1);
    let (mut r, mut g, mut b, mut n) = (0u64, 0u64, 0u64, 0u64);
    let mut i = 0;
    while i < pixels {
        let o = i * 4;
        r += bytes[o] as u64;
        g += bytes[o + 1] as u64;
        b += bytes[o + 2] as u64;
        n += 1;
        i += step;
    }
    (
        ((r / n.max(1)) as u8).max(24),
        ((g / n.max(1)) as u8).max(28),
        ((b / n.max(1)) as u8).max(38),
    )
}

fn extract_video_frame(
    sample: &IMFSample,
    mode: VideoPixelMode,
    width: u32,
    height: u32,
    default_stride: i32,
    explicit_plane_h: Option<usize>,
) -> Result<SharedPixelBuffer<Rgba8Pixel>> {
    unsafe {
        let buf: IMFMediaBuffer = sample.ConvertToContiguousBuffer()?;

        if mode == VideoPixelMode::Rgb32 {
            if let Ok(buf2d) = buf.cast::<IMF2DBuffer>() {
                let mut scanline0: *mut u8 = std::ptr::null_mut();
                let mut pitch: i32 = 0;
                if buf2d.Lock2D(&mut scanline0, &mut pitch).is_ok() {
                    let res = if !scanline0.is_null() && pitch != 0 {
                        Ok(bgra_rows_to_rgba(scanline0, pitch as isize, width, height))
                    } else {
                        Err(anyhow!("Null Lock2D buffer"))
                    };
                    let _ = buf2d.Unlock2D();
                    return res;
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
                    let avail_rows = ((cur_len as usize) / abs_stride).min(height as usize) as u32;
                    if avail_rows == 0 {
                        Err(anyhow!("Short RGB32 buffer"))
                    } else if default_stride < 0 {
                        let top = ptr.add((avail_rows as usize - 1) * abs_stride);
                        Ok(bgra_rows_to_rgba(
                            top,
                            -(abs_stride as isize),
                            width,
                            avail_rows,
                        ))
                    } else {
                        Ok(bgra_rows_to_rgba(ptr, abs_stride as isize, width, avail_rows))
                    }
                }
                VideoPixelMode::Nv12 => {
                    let abs_stride = default_stride.unsigned_abs().max(width) as usize;
                    let slice = std::slice::from_raw_parts(ptr, cur_len as usize);
                    Ok(nv12_to_rgba(slice, abs_stride, width, height, explicit_plane_h))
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

fn update_ui_duration(
    duration_shared: &Arc<Mutex<f64>>,
    duration_known: &Arc<AtomicBool>,
    ui_weak: &Weak<AppWindow>,
    secs: f64,
) {
    if secs < 1.0 {
        return;
    }
    *duration_shared.lock() = secs;
    duration_known.store(true, Ordering::Release);
    let dur_fmt = format!("{}:{:02}", (secs as u64) / 60, (secs as u64) % 60);
    let ui_c = ui_weak.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(app) = ui_c.upgrade() {
            app.set_duration_text(SharedString::from(dur_fmt.as_str()));
        }
    });
}

/// Native Windows H.264 MFT decoder (`CLSID_CMSH264DecoderMFT`) outputting CPU-readable NV12.
struct MftH264Decoder {
    mft: IMFTransform,
    display_w: u32,
    display_h: u32,
    decoded_w: u32,
    decoded_h: u32,
    stride: i32,
    mft_provides_samples: bool,
    output_buf_size: u32,
}

impl MftH264Decoder {
    fn new(width: u32, height: u32) -> Result<Self> {
        unsafe {
            let mft: IMFTransform = CoCreateInstance(
                &CLSID_CMSH264_DECODER_MFT,
                None::<&IUnknown>,
                CLSCTX_INPROC_SERVER,
            )
            .map_err(|e| anyhow!("CoCreateInstance(CMSH264DecoderMFT) failed: {e}"))?;

            let in_mt = MFCreateMediaType()?;
            in_mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            in_mt.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
            let packed_size = ((width as u64) << 32) | (height as u64);
            let _ = in_mt.SetUINT64(&MF_MT_FRAME_SIZE, packed_size);
            mft.SetInputType(0, &in_mt, 0)
                .map_err(|e| anyhow!("MFT SetInputType(H264) failed: {e}"))?;

            let mut dec = Self {
                mft,
                display_w: width,
                display_h: height,
                decoded_w: width,
                decoded_h: height,
                stride: width as i32,
                mft_provides_samples: false,
                output_buf_size: (width * height * 3) / 2,
            };
            dec.negotiate_nv12_output()?;
            let _ = dec.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0);
            let _ = dec.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0);
            Ok(dec)
        }
    }

    fn negotiate_nv12_output(&mut self) -> Result<()> {
        unsafe {
            let mut selected = false;
            for idx in 0..32u32 {
                let Ok(mt) = self.mft.GetOutputAvailableType(0, idx) else {
                    break;
                };
                if let Ok(sub) = mt.GetGUID(&MF_MT_SUBTYPE) {
                    if sub == MFVideoFormat_NV12 {
                        self.mft
                            .SetOutputType(0, &mt, 0)
                            .map_err(|e| anyhow!("MFT SetOutputType(NV12) failed: {e}"))?;
                        selected = true;
                        break;
                    }
                }
            }
            if !selected {
                let nv12 = MFCreateMediaType()?;
                nv12.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                nv12.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
                let packed = ((self.display_w as u64) << 32) | (self.display_h as u64);
                let _ = nv12.SetUINT64(&MF_MT_FRAME_SIZE, packed);
                self.mft
                    .SetOutputType(0, &nv12, 0)
                    .map_err(|e| anyhow!("MFT fallback SetOutputType(NV12) failed: {e}"))?;
            }

            if let Ok(cur) = self.mft.GetOutputCurrentType(0) {
                if let Ok(fs) = cur.GetUINT64(&MF_MT_FRAME_SIZE) {
                    let dw = (fs >> 32) as u32;
                    let dh = (fs & 0xFFFF_FFFF) as u32;
                    if dw > 0 && dh > 0 {
                        self.decoded_w = dw;
                        self.decoded_h = dh;
                        if self.display_w == 0 || self.display_w > dw {
                            self.display_w = dw;
                        }
                        if self.display_h == 0 || self.display_h > dh {
                            self.display_h = dh;
                        }
                    }
                }
                self.stride = cur
                    .GetUINT32(&MF_MT_DEFAULT_STRIDE)
                    .map(|v| v as i32)
                    .unwrap_or(self.decoded_w as i32);
            }

            let info = self.mft.GetOutputStreamInfo(0)?;
            // 0x100 = MFT_OUTPUT_STREAM_PROVIDES_SAMPLES, 0x200 = MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES
            self.mft_provides_samples = (info.dwFlags & 0x300) != 0;
            let min_nv12 = (self.decoded_w.max(self.display_w)
                * self.decoded_h.max(self.display_h)
                * 3)
                / 2;
            self.output_buf_size = info.cbSize.max(min_nv12).max(65_536);
            Ok(())
        }
    }

    fn flush(&self) {
        unsafe {
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
        }
    }

    fn drain_command(&self) {
        unsafe {
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0);
        }
    }

    fn feed_sample(&mut self, annex_b: &[u8], pts_100ns: i64, dur_100ns: i64) -> Result<bool> {
        unsafe {
            let sample = MFCreateSample()?;
            let buf = MFCreateMemoryBuffer(annex_b.len().max(1) as u32)?;
            let mut ptr: *mut u8 = std::ptr::null_mut();
            buf.Lock(&mut ptr, None, None)?;
            if !ptr.is_null() && !annex_b.is_empty() {
                std::ptr::copy_nonoverlapping(annex_b.as_ptr(), ptr, annex_b.len());
            }
            let _ = buf.Unlock();
            buf.SetCurrentLength(annex_b.len() as u32)?;
            sample.AddBuffer(&buf)?;
            let _ = sample.SetSampleTime(pts_100ns);
            let _ = sample.SetSampleDuration(dur_100ns);

            match self.mft.ProcessInput(0, &sample, 0) {
                Ok(()) => Ok(true),
                Err(e) if e.code().0 == HR_NOT_ACCEPTING => Ok(false),
                Err(e) => Err(anyhow!("MFT ProcessInput failed: {e}")),
            }
        }
    }

    fn pull_frame(&mut self) -> Result<Option<(SharedPixelBuffer<Rgba8Pixel>, u64)>> {
        unsafe {
            for _ in 0..4 {
                let pre_sample = if self.mft_provides_samples {
                    None
                } else {
                    let s = MFCreateSample()?;
                    let b = MFCreateMemoryBuffer(self.output_buf_size)?;
                    s.AddBuffer(&b)?;
                    Some(s)
                };

                let mut out_bufs = [MFT_OUTPUT_DATA_BUFFER {
                    dwStreamID: 0,
                    pSample: ManuallyDrop::new(pre_sample),
                    dwStatus: 0,
                    pEvents: ManuallyDrop::new(None),
                }];
                let mut status: u32 = 0;
                let res = self.mft.ProcessOutput(0, &mut out_bufs, &mut status);
                let [out_buf] = out_bufs;
                let returned_sample = ManuallyDrop::into_inner(out_buf.pSample);
                let _returned_events = ManuallyDrop::into_inner(out_buf.pEvents);

                match res {
                    Ok(()) => {
                        let Some(sample) = returned_sample else {
                            return Ok(None);
                        };
                        let ts_100ns = sample.GetSampleTime().unwrap_or(0);
                        let pts_ms = (ts_100ns.max(0) / 10_000) as u64;
                        let rgba = extract_video_frame(
                            &sample,
                            VideoPixelMode::Nv12,
                            self.display_w,
                            self.display_h,
                            self.stride,
                            Some(self.decoded_h as usize),
                        )?;
                        return Ok(Some((rgba, pts_ms)));
                    }
                    Err(e) if e.code().0 == HR_STREAM_CHANGE => {
                        self.negotiate_nv12_output()?;
                        continue;
                    }
                    Err(e) if e.code().0 == HR_NEED_MORE_INPUT => {
                        return Ok(None);
                    }
                    Err(e) => return Err(anyhow!("MFT ProcessOutput failed: {e}")),
                }
            }
            Ok(None)
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_mf_playback(
    video_source: Option<String>,
    video_proxy_stream: Option<Arc<RegisteredStream>>,
    audio_source: Option<String>,
    rt_handle: tokio::runtime::Handle,
    initial_audio_only: bool,
    initial_muted: bool,
    initial_volume: f32,
    initial_speed: f32,
    initial_eq_preset: u8,
    initial_loudness_norm: bool,
    ui_weak: Weak<AppWindow>,
    pip_weak: Weak<PipWindow>,
    pip_open: Arc<AtomicBool>,
    on_video_failed: Arc<dyn Fn(String) + Send + Sync + 'static>,
) -> MfSessionHandles {
    let duration_secs = Arc::new(Mutex::new(240.0f64));
    let duration_known = Arc::new(AtomicBool::new(false));
    let position_ms = Arc::new(AtomicU64::new(0));
    let paused = Arc::new(AtomicBool::new(false));
    let muted = Arc::new(AtomicBool::new(initial_muted));
    let volume_bits = Arc::new(AtomicU32::new(initial_volume.clamp(0.0, 1.0).to_bits()));
    let speed_bits = Arc::new(AtomicU32::new(initial_speed.clamp(0.5, 2.0).to_bits()));
    let audio_only = Arc::new(AtomicBool::new(initial_audio_only));
    let eq_preset = Arc::new(AtomicU8::new(initial_eq_preset));
    let loudness_norm = Arc::new(AtomicBool::new(initial_loudness_norm));
    let stop = Arc::new(AtomicBool::new(false));
    let eof = Arc::new(AtomicBool::new(false));
    let video_seek_ms = Arc::new(AtomicI64::new(-1));
    let audio_seek_ms = Arc::new(AtomicI64::new(-1));
    let seek_gen = Arc::new(AtomicU64::new(0));

    let audio_clock_ms = Arc::new(AtomicU64::new(0));
    let audio_clock_active = Arc::new(AtomicBool::new(false));
    let video_frames_rendered = Arc::new(AtomicU64::new(0));
    let spectrum_lo = Arc::new(AtomicU64::new(0));
    let spectrum_hi = Arc::new(AtomicU64::new(0));

    let resolved_audio_src = audio_source.or_else(|| video_source.clone());
    let has_audio_stream = resolved_audio_src.is_some();

    if let Some(aud_src) = resolved_audio_src {
        let a_dur = duration_secs.clone();
        let a_dur_known = duration_known.clone();
        let a_pos = position_ms.clone();
        let a_paused = paused.clone();
        let a_muted = muted.clone();
        let a_vol = volume_bits.clone();
        let a_speed = speed_bits.clone();
        let a_only = audio_only.clone();
        let a_eq = eq_preset.clone();
        let a_norm = loudness_norm.clone();
        let a_stop = stop.clone();
        let a_eof = eof.clone();
        let a_seek = audio_seek_ms.clone();
        let a_clk = audio_clock_ms.clone();
        let a_clk_active = audio_clock_active.clone();
        let a_spec_lo = spectrum_lo.clone();
        let a_spec_hi = spectrum_hi.clone();
        let a_vid_frames = video_frames_rendered.clone();
        let a_ui = ui_weak.clone();
        let a_pip = pip_weak.clone();
        let a_pip_open = pip_open.clone();
        let has_video = video_source.is_some();

        std::thread::spawn(move || {
            let _ = run_mf_audio_thread(
                aud_src,
                a_dur,
                a_dur_known,
                a_pos,
                a_paused,
                a_muted,
                a_vol,
                a_speed,
                a_only,
                a_eq,
                a_norm,
                a_spec_lo,
                a_spec_hi,
                has_video,
                a_vid_frames,
                a_stop,
                a_eof,
                a_seek,
                a_clk,
                a_clk_active,
                a_ui,
                a_pip,
                a_pip_open,
            );
        });
    }

    if let Some(vid_src) = video_source {
        let (frame_tx, frame_rx) = sync_channel::<MfReadyFrame>(6);

        let pres_paused = paused.clone();
        let pres_speed = speed_bits.clone();
        let pres_audio_only = audio_only.clone();
        let pres_stop = stop.clone();
        let pres_eof = eof.clone();
        let pres_audio_clock = audio_clock_ms.clone();
        let pres_audio_active = audio_clock_active.clone();
        let pres_pos = position_ms.clone();
        let pres_seek_gen = seek_gen.clone();
        let pres_vid_frames = video_frames_rendered.clone();
        let pres_ui = ui_weak.clone();

        std::thread::spawn(move || {
            let _timer = HighResTimerGuard::enable();
            let frame_pending = Arc::new(AtomicBool::new(false));
            let mut last_wall_tick = Instant::now();
            let mut wall_clock_ms: f64 = 0.0;
            let mut base_pts: Option<u64> = None;
            let mut last_gen: u64 = 0;
            let mut last_sec: u64 = u64::MAX;
            let mut consecutive_drops: u32 = 0;

            'frames: while let Ok(frame) = frame_rx.recv() {
                if pres_stop.load(Ordering::Relaxed) {
                    break;
                }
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
                    while pres_paused.load(Ordering::Relaxed) && !pres_stop.load(Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_millis(8));
                    }
                    last_wall_tick = Instant::now();
                    if pres_stop.load(Ordering::Relaxed) {
                        break;
                    }
                }

                if base_pts.is_none() {
                    if has_audio_stream && !pres_audio_active.load(Ordering::Acquire) {
                        let wait_start = Instant::now();
                        while !pres_audio_active.load(Ordering::Acquire)
                            && !pres_stop.load(Ordering::Relaxed)
                            && wait_start.elapsed() < Duration::from_millis(350)
                        {
                            std::thread::sleep(Duration::from_millis(4));
                        }
                    }
                    last_wall_tick = Instant::now();
                    wall_clock_ms = frame.pts_ms as f64;
                    set_ui_status(&pres_ui, "");
                    base_pts = Some(frame.pts_ms);
                }

                loop {
                    if pres_stop.load(Ordering::Relaxed) {
                        return;
                    }
                    if pres_seek_gen.load(Ordering::Acquire) != frame.seek_gen {
                        continue 'frames;
                    }
                    if pres_paused.load(Ordering::Relaxed) {
                        while pres_paused.load(Ordering::Relaxed)
                            && !pres_stop.load(Ordering::Relaxed)
                        {
                            std::thread::sleep(Duration::from_millis(8));
                        }
                        last_wall_tick = Instant::now();
                        continue;
                    }

                    let now_ms = if pres_audio_active.load(Ordering::Acquire) {
                        pres_audio_clock.load(Ordering::Relaxed)
                    } else {
                        let dt = last_wall_tick.elapsed().as_secs_f64() * 1000.0;
                        last_wall_tick = Instant::now();
                        let speed = f32::from_bits(pres_speed.load(Ordering::Relaxed))
                            .clamp(0.5, 2.0) as f64;
                        wall_clock_ms += dt * speed;
                        wall_clock_ms as u64
                    };

                    if frame.pts_ms <= now_ms {
                        if now_ms.saturating_sub(frame.pts_ms) > 130
                            && consecutive_drops < 2
                            && last_sec != u64::MAX
                        {
                            consecutive_drops += 1;
                            continue 'frames;
                        }
                        break;
                    }

                    let wait_ms = frame.pts_ms - now_ms;
                    if wait_ms > 2_500 {
                        last_wall_tick = Instant::now();
                        wall_clock_ms = frame.pts_ms as f64;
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
                pres_vid_frames.fetch_add(1, Ordering::Relaxed);

                let sec = frame.pts_ms / 1000;
                let progress =
                    (frame.pts_ms as f64 / frame.total_ms.max(1.0)).clamp(0.0, 1.0) as f32;

                if pres_audio_only.load(Ordering::Relaxed) {
                    if sec != last_sec {
                        last_sec = sec;
                        let ts = format!("{}:{:02}", sec / 60, sec % 60);
                        let ui_c = pres_ui.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(app) = ui_c.upgrade() {
                                app.set_playback_progress(progress);
                                app.set_current_time_text(SharedString::from(ts.as_str()));
                            }
                        });
                    }
                    continue;
                }

                if frame_pending
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                    .is_err()
                {
                    continue;
                }

                let time_text = if sec != last_sec {
                    last_sec = sec;
                    Some(format!("{}:{:02}", sec / 60, sec % 60))
                } else {
                    None
                };

                let ui_c = pres_ui.clone();
                let pip_c = pip_weak.clone();
                let update_pip = pip_open.load(Ordering::Relaxed);
                let pending = frame_pending.clone();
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
                            pip.set_progress(progress);
                        }
                    }
                    pending.store(false, Ordering::Release);
                });
            }
            if !has_audio_stream
                && !pres_stop.load(Ordering::Relaxed)
                && pres_vid_frames.load(Ordering::Relaxed) > 0
            {
                pres_eof.store(true, Ordering::Release);
            }
        });

        let v_dur = duration_secs.clone();
        let v_dur_known = duration_known.clone();
        let v_paused = paused.clone();
        let v_stop = stop.clone();
        let v_seek = video_seek_ms.clone();
        let v_seek_gen = seek_gen.clone();
        let v_ui = ui_weak;

        std::thread::spawn(move || {
            if let Err(err) = run_mf_video_thread(
                vid_src,
                video_proxy_stream,
                rt_handle,
                v_dur,
                v_dur_known,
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
        volume_bits,
        speed_bits,
        audio_only,
        eq_preset,
        loudness_norm,
        stop,
        eof,
        video_seek_ms,
        audio_seek_ms,
        seek_gen,
        spectrum_lo,
        spectrum_hi,
    }
}

#[allow(clippy::too_many_arguments)]
fn run_mf_video_thread(
    url_or_path: String,
    proxy_stream: Option<Arc<RegisteredStream>>,
    rt_handle: tokio::runtime::Handle,
    duration_shared: Arc<Mutex<f64>>,
    duration_known: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    pending_seek_ms: Arc<AtomicI64>,
    seek_gen: Arc<AtomicU64>,
    frame_tx: std::sync::mpsc::SyncSender<MfReadyFrame>,
    ui_weak: Weak<AppWindow>,
) -> Result<()> {
    let _guard = ComMfGuard::init()?;

    // Primary path: direct pure-Rust MP4/DASH-fMP4 demuxer + native Windows H.264 MFT decoder.
    // Bypasses MFNETSOURCE HTTP & Windows MPEG-4 File Source DASH ENDOFSTREAM bugs completely.
    let direct_source: Option<Box<dyn RandomAccessSource>> = if let Some(stream) = proxy_stream {
        Some(Box::new(ProxyByteSource::new(stream, rt_handle)))
    } else if !url_or_path.starts_with("http://") && !url_or_path.starts_with("https://") {
        FileByteSource::open(&url_or_path)
            .ok()
            .map(|f| Box::new(f) as Box<dyn RandomAccessSource>)
    } else {
        None
    };

    if let Some(src) = direct_source {
        match run_direct_h264_mft_pipeline(
            src,
            &duration_shared,
            &duration_known,
            &paused,
            &stop,
            &pending_seek_ms,
            &seek_gen,
            &frame_tx,
            &ui_weak,
        ) {
            Ok(()) => return Ok(()),
            Err(direct_err) => {
                if stop.load(Ordering::Relaxed) {
                    return Ok(());
                }
                // Fall back to IMFSourceReader only if direct H.264 MP4 path didn't apply
                if let Err(sr_err) = run_source_reader_video_fallback(
                    &url_or_path,
                    &duration_shared,
                    &duration_known,
                    &paused,
                    &stop,
                    &pending_seek_ms,
                    &seek_gen,
                    &frame_tx,
                    &ui_weak,
                ) {
                    return Err(anyhow!("{direct_err} | fallback: {sr_err}"));
                }
                return Ok(());
            }
        }
    }

    run_source_reader_video_fallback(
        &url_or_path,
        &duration_shared,
        &duration_known,
        &paused,
        &stop,
        &pending_seek_ms,
        &seek_gen,
        &frame_tx,
        &ui_weak,
    )
}

#[allow(clippy::too_many_arguments)]
fn run_direct_h264_mft_pipeline(
    source: Box<dyn RandomAccessSource>,
    duration_shared: &Arc<Mutex<f64>>,
    duration_known: &Arc<AtomicBool>,
    paused: &Arc<AtomicBool>,
    stop: &Arc<AtomicBool>,
    pending_seek_ms: &Arc<AtomicI64>,
    seek_gen: &Arc<AtomicU64>,
    frame_tx: &std::sync::mpsc::SyncSender<MfReadyFrame>,
    ui_weak: &Weak<AppWindow>,
) -> Result<()> {
    set_ui_status(ui_weak, "Reading MP4 stream headers...");
    let mut demuxer = Mp4H264Demuxer::open(source)?;

    set_ui_status(ui_weak, "Starting Windows H.264 decoder...");
    let mut decoder = MftH264Decoder::new(demuxer.width, demuxer.height)?;

    let total_secs = demuxer.duration_secs.max(1.0);
    if total_secs > 1.5 {
        update_ui_duration(duration_shared, duration_known, ui_weak, total_secs);
    }

    let mut frame_counter: u64 = 0;
    let mut skip_until_ms: Option<u64> = None;

    let emit_decoded = |rgba: SharedPixelBuffer<Rgba8Pixel>,
                            pts_ms: u64,
                            skip_ref: &mut Option<u64>,
                            counter: &mut u64|
     -> bool {
        if let Some(floor) = *skip_ref {
            if pts_ms < floor {
                return true;
            }
            *skip_ref = None;
        }
        *counter += 1;
        let ambient = (*counter % 8 == 1).then(|| sample_ambient_color(&rgba));
        let cur_total_ms = (*duration_shared.lock()).max(1.0) * 1000.0;
        frame_tx
            .send(MfReadyFrame {
                rgba,
                pts_ms,
                total_ms: cur_total_ms,
                seek_gen: seek_gen.load(Ordering::Acquire),
                ambient,
            })
            .is_ok()
    };

    while !stop.load(Ordering::Relaxed) {
        let req_seek = pending_seek_ms.swap(-1, Ordering::AcqRel);
        if req_seek >= 0 {
            let target_ms = req_seek as u64;
            let _ = demuxer.seek_to_ms(target_ms);
            decoder.flush();
            skip_until_ms = (target_ms > 200).then(|| target_ms.saturating_sub(80));
        }

        if paused.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(12));
            continue;
        }

        let Some(sample) = demuxer.next_sample()? else {
            decoder.drain_command();
            while let Ok(Some((rgba, pts_ms))) = decoder.pull_frame() {
                if !emit_decoded(rgba, pts_ms, &mut skip_until_ms, &mut frame_counter) {
                    break;
                }
            }
            break;
        };

        // Feed compressed Annex-B frame; if MFT queue is full, drain decoded frames first.
        let mut accepted = decoder.feed_sample(&sample.annex_b, sample.pts_100ns, sample.dur_100ns)?;
        if !accepted {
            while let Some((rgba, pts_ms)) = decoder.pull_frame()? {
                if !emit_decoded(rgba, pts_ms, &mut skip_until_ms, &mut frame_counter) {
                    return Ok(());
                }
            }
            accepted = decoder.feed_sample(&sample.annex_b, sample.pts_100ns, sample.dur_100ns)?;
        }

        if accepted {
            while let Some((rgba, pts_ms)) = decoder.pull_frame()? {
                if !emit_decoded(rgba, pts_ms, &mut skip_until_ms, &mut frame_counter) {
                    return Ok(());
                }
            }
        }
    }

    if frame_counter == 0 && !stop.load(Ordering::Relaxed) {
        return Err(anyhow!("H.264 MFT decoded 0 frames"));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn run_source_reader_video_fallback(
    url_or_path: &str,
    duration_shared: &Arc<Mutex<f64>>,
    duration_known: &Arc<AtomicBool>,
    paused: &Arc<AtomicBool>,
    stop: &Arc<AtomicBool>,
    pending_seek_ms: &Arc<AtomicI64>,
    seek_gen: &Arc<AtomicU64>,
    frame_tx: &std::sync::mpsc::SyncSender<MfReadyFrame>,
    ui_weak: &Weak<AppWindow>,
) -> Result<()> {
    let (reader, mode) = match create_source_reader(url_or_path, false)
        .and_then(|r| configure_video_output(&r, false).map(|m| (r, m)))
    {
        Ok(pair) => pair,
        Err(_) => {
            let r = create_source_reader(url_or_path, true)?;
            let m = configure_video_output(&r, true)?;
            (r, m)
        }
    };
    let (mut width, mut height, mut stride) = query_video_geometry(&reader, mode)?;

    if let Some(dur) = query_reader_duration_secs(&reader) {
        update_ui_duration(duration_shared, duration_known, ui_weak, dur);
    }

    let video_idx = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
    let mut frame_counter: u64 = 0;
    let mut skip_until_ms: Option<u64> = None;
    let mut consecutive_extract_errs: u32 = 0;

    while !stop.load(Ordering::Relaxed) {
        let req_seek = pending_seek_ms.swap(-1, Ordering::AcqRel);
        if req_seek >= 0 {
            let target_ms = req_seek as u64;
            let target_100ns = (target_ms as i64).saturating_mul(10_000);
            unsafe {
                let _ = reader.Flush(video_idx);
                let _ = reader.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(target_100ns));
            }
            skip_until_ms = (target_ms > 200).then(|| target_ms.saturating_sub(80));
        }

        if paused.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(12));
            continue;
        }

        let mut actual_idx: u32 = 0;
        let mut flags: u32 = 0;
        let mut ts_100ns: i64 = 0;
        let mut sample_opt: Option<IMFSample> = None;

        if let Err(err) = unsafe {
            reader.ReadSample(
                video_idx,
                0,
                Some(&mut actual_idx),
                Some(&mut flags),
                Some(&mut ts_100ns),
                Some(&mut sample_opt),
            )
        } {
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
            if frame_counter == 0 {
                return Err(anyhow!("Source reader hit EOF before first video frame"));
            }
            break;
        }
        if (flags & (MF_SOURCE_READERF_STREAMTICK.0 as u32)) != 0 {
            continue;
        }
        let Some(sample) = sample_opt else { continue };

        let pts_ms = (ts_100ns.max(0) / 10_000) as u64;
        if let Some(floor) = skip_until_ms {
            if pts_ms < floor {
                continue;
            }
            skip_until_ms = None;
        }

        let rgba = match extract_video_frame(&sample, mode, width, height, stride, None) {
            Ok(buf) => {
                consecutive_extract_errs = 0;
                buf
            }
            Err(err) => {
                consecutive_extract_errs += 1;
                if consecutive_extract_errs >= 12 {
                    return Err(anyhow!("Video frame decode failed: {err}"));
                }
                continue;
            }
        };

        frame_counter += 1;
        let ambient = (frame_counter % 8 == 1).then(|| sample_ambient_color(&rgba));
        let cur_total_ms = (*duration_shared.lock()).max(1.0) * 1000.0;

        if frame_tx
            .send(MfReadyFrame {
                rgba,
                pts_ms,
                total_ms: cur_total_ms,
                seek_gen: seek_gen.load(Ordering::Acquire),
                ambient,
            })
            .is_err()
        {
            break;
        }
    }

    if frame_counter == 0 && !stop.load(Ordering::Relaxed) {
        return Err(anyhow!("No video frames decoded"));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn run_mf_audio_thread(
    url_or_path: String,
    duration_shared: Arc<Mutex<f64>>,
    duration_known: Arc<AtomicBool>,
    position_shared: Arc<AtomicU64>,
    paused: Arc<AtomicBool>,
    muted: Arc<AtomicBool>,
    volume_bits: Arc<AtomicU32>,
    speed_bits: Arc<AtomicU32>,
    audio_only: Arc<AtomicBool>,
    eq_preset: Arc<AtomicU8>,
    loudness_norm: Arc<AtomicBool>,
    spectrum_lo: Arc<AtomicU64>,
    spectrum_hi: Arc<AtomicU64>,
    has_video: bool,
    video_frames_rendered: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    eof: Arc<AtomicBool>,
    pending_seek_ms: Arc<AtomicI64>,
    audio_clock_ms: Arc<AtomicU64>,
    audio_clock_active: Arc<AtomicBool>,
    ui_weak: Weak<AppWindow>,
    pip_weak: Weak<PipWindow>,
    pip_open: Arc<AtomicBool>,
) -> Result<()> {
    let _guard = ComMfGuard::init()?;

    let reader = create_source_reader(&url_or_path, false)?;
    let (mut src_rate, mut src_channels) = configure_audio_output(&reader)?;

    if let Some(dur) = query_reader_duration_secs(&reader) {
        if !duration_known.load(Ordering::Acquire) {
            update_ui_duration(&duration_shared, &duration_known, &ui_weak, dur);
        }
    }
    if !has_video {
        set_ui_status(&ui_weak, "Audio-only playback active");
    }

    let sink = open_wasapi_output(
        0,
        audio_clock_ms.clone(),
        audio_clock_active,
        paused.clone(),
        muted,
        volume_bits,
        speed_bits.clone(),
        eq_preset,
        loudness_norm,
        spectrum_lo,
        spectrum_hi,
    )?;

    let audio_idx = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
    let mut pcm_scratch: Vec<f32> = Vec::with_capacity(8192);
    let mut adapted: Vec<f32> = Vec::with_capacity(8192);
    let mut skip_until_ms: Option<u64> = None;
    let mut last_ui_quarter: u64 = u64::MAX;
    let mut reached_eos = false;

    while !stop.load(Ordering::Relaxed) {
        let req_seek = pending_seek_ms.swap(-1, Ordering::AcqRel);
        if req_seek >= 0 {
            let target_ms = req_seek as u64;
            let target_100ns = (target_ms as i64).saturating_mul(10_000);
            sink.ring.clear();
            sink.clock_accum_us.store(0, Ordering::Relaxed);
            sink.base_ms.store(target_ms, Ordering::Relaxed);
            audio_clock_ms.store(target_ms, Ordering::Relaxed);
            unsafe {
                let _ = reader.Flush(audio_idx);
                let _ = reader.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(target_100ns));
            }
            skip_until_ms = (target_ms > 200).then(|| target_ms.saturating_sub(40));
            last_ui_quarter = u64::MAX;
        }

        if paused.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(12));
            continue;
        }

        let mut actual_idx: u32 = 0;
        let mut flags: u32 = 0;
        let mut ts_100ns: i64 = 0;
        let mut sample_opt: Option<IMFSample> = None;

        if unsafe {
            reader.ReadSample(
                audio_idx,
                0,
                Some(&mut actual_idx),
                Some(&mut flags),
                Some(&mut ts_100ns),
                Some(&mut sample_opt),
            )
        }
        .is_err()
        {
            break;
        }

        if (flags & (MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32)) != 0 {
            unsafe {
                if let Ok(mt) = reader.GetCurrentMediaType(audio_idx) {
                    src_rate = mt.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND).unwrap_or(src_rate);
                    src_channels =
                        mt.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS).unwrap_or(src_channels as u32) as usize;
                }
            }
        }
        if (flags & (MF_SOURCE_READERF_ENDOFSTREAM.0 as u32)) != 0 {
            reached_eos = true;
            break;
        }
        let Some(sample) = sample_opt else { continue };

        let pts_ms = (ts_100ns.max(0) / 10_000) as u64;
        if let Some(floor) = skip_until_ms {
            if pts_ms < floor {
                continue;
            }
            skip_until_ms = None;
            sink.clock_accum_us.store(0, Ordering::Relaxed);
            sink.base_ms.store(pts_ms, Ordering::Relaxed);
            audio_clock_ms.store(pts_ms, Ordering::Relaxed);
        }

        unsafe {
            let Ok(buf) = sample.ConvertToContiguousBuffer() else { continue };
            let mut ptr: *mut u8 = std::ptr::null_mut();
            let mut max_len: u32 = 0;
            let mut cur_len: u32 = 0;
            if buf.Lock(&mut ptr, Some(&mut max_len), Some(&mut cur_len)).is_ok() {
                if !ptr.is_null() && cur_len >= 4 {
                    let raw = std::slice::from_raw_parts(ptr, (cur_len as usize) & !3);
                    pcm_scratch.clear();
                    pcm_scratch.extend(
                        raw.chunks_exact(4)
                            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])),
                    );
                    let speed = f32::from_bits(speed_bits.load(Ordering::Relaxed)).clamp(0.5, 2.0) as f64;
                    let eff_src_rate = ((src_rate.max(8_000) as f64) * speed)
                        .round()
                        .clamp(4_000.0, 384_000.0) as u32;
                    adapt_pcm(
                        &pcm_scratch,
                        src_channels.max(1),
                        eff_src_rate,
                        sink.dst_channels,
                        sink.dst_rate,
                        &mut adapted,
                    );
                    sink.ring.push_slice(&adapted, &stop);
                }
                let _ = buf.Unlock();
            }
        }

        // Always keep scrubber & elapsed timer live whenever audio-only OR video hasn't rendered yet
        let video_driving_ui =
            has_video && !audio_only.load(Ordering::Relaxed) && video_frames_rendered.load(Ordering::Relaxed) > 0;
        if !video_driving_ui {
            let clk = audio_clock_ms.load(Ordering::Relaxed);
            position_shared.store(clk, Ordering::Relaxed);
            let quarter = clk / 250;
            if quarter != last_ui_quarter {
                last_ui_quarter = quarter;
                let total_secs = (*duration_shared.lock()).max(1.0);
                let progress = (clk as f64 / (total_secs * 1000.0)).clamp(0.0, 1.0) as f32;
                let sec = clk / 1000;
                let ts = format!("{}:{:02}", sec / 60, sec % 60);
                let ui_c = ui_weak.clone();
                let pip_c = pip_weak.clone();
                let update_pip = pip_open.load(Ordering::Relaxed);
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(app) = ui_c.upgrade() {
                        app.set_playback_progress(progress);
                        app.set_current_time_text(SharedString::from(ts.as_str()));
                    }
                    if update_pip {
                        if let Some(pip) = pip_c.upgrade() {
                            pip.set_progress(progress);
                        }
                    }
                });
            }
        }
    }

    if reached_eos && !stop.load(Ordering::Relaxed) {
        let drain_start = Instant::now();
        while sink.ring.len() > 0
            && !stop.load(Ordering::Relaxed)
            && drain_start.elapsed() < Duration::from_millis(1200)
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        if !stop.load(Ordering::Relaxed) {
            eof.store(true, Ordering::Release);
        }
    }

    drop(sink);
    Ok(())
}
