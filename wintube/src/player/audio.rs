use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::SampleFormat;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::{FormatOptions, SeekMode, SeekTo};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;

use crate::player::engine::{GrowingMediaBuffer, GrowingMediaReader};

/// Pure-Rust bounded PCM audio ring buffer written from scratch.
pub struct AudioRing {
    buf: Mutex<VecDeque<f32>>,
    capacity: usize,
}

impl AudioRing {
    pub fn new(capacity: usize) -> Self {
        Self {
            buf: Mutex::new(VecDeque::with_capacity(capacity)),
            capacity,
        }
    }

    pub fn clear(&self) {
        if let Ok(mut guard) = self.buf.lock() {
            guard.clear();
        }
    }

    pub fn push_slice(&self, samples: &[f32], stop: &AtomicBool) {
        let mut offset = 0usize;
        while offset < samples.len() && !stop.load(Ordering::Relaxed) {
            if let Ok(mut guard) = self.buf.lock() {
                let free = self.capacity.saturating_sub(guard.len());
                if free > 0 {
                    let take = free.min(samples.len() - offset);
                    guard.extend(&samples[offset..offset + take]);
                    offset += take;
                    continue;
                }
            }
            std::thread::sleep(Duration::from_millis(3));
        }
    }

    /// Pops up to `out.len()` samples and returns how many real decoded samples were popped.
    pub fn pop_f32(&self, out: &mut [f32], paused: bool, muted: bool) -> usize {
        if paused {
            out.fill(0.0);
            return 0;
        }
        let mut popped = 0usize;
        if let Ok(mut guard) = self.buf.lock() {
            for sample in out.iter_mut() {
                if let Some(v) = guard.pop_front() {
                    *sample = if muted { 0.0 } else { v };
                    popped += 1;
                } else {
                    *sample = 0.0;
                }
            }
        } else {
            out.fill(0.0);
        }
        popped
    }
}

/// Resamples interleaved PCM f32 frames from (src_rate, src_ch) to Windows WASAPI (dst_rate, dst_ch).
pub fn adapt_pcm(
    input: &[f32],
    src_ch: usize,
    src_rate: u32,
    dst_ch: usize,
    dst_rate: u32,
    out: &mut Vec<f32>,
) {
    out.clear();
    if src_ch == 0 || dst_ch == 0 || input.is_empty() {
        return;
    }
    let src_frames = input.len() / src_ch;
    if src_frames == 0 {
        return;
    }

    if src_rate == dst_rate && src_ch == dst_ch {
        out.extend_from_slice(input);
        return;
    }

    let ratio = src_rate as f64 / dst_rate.max(1) as f64;
    let dst_frames = ((src_frames as f64) / ratio).round().max(1.0) as usize;
    out.reserve(dst_frames * dst_ch);

    for df in 0..dst_frames {
        let src_pos = df as f64 * ratio;
        let idx0 = (src_pos.floor() as usize).min(src_frames - 1);
        let idx1 = (idx0 + 1).min(src_frames - 1);
        let frac = (src_pos - idx0 as f64) as f32;

        for dc in 0..dst_ch {
            let sc = if dc < src_ch { dc } else { dc % src_ch };
            let s0 = input[idx0 * src_ch + sc];
            let s1 = input[idx1 * src_ch + sc];
            out.push(s0 + (s1 - s0) * frac);
        }
    }
}

pub struct WasapiSink {
    pub _stream: cpal::Stream,
    pub ring: Arc<AudioRing>,
    pub dst_channels: usize,
    pub dst_rate: u32,
    pub base_ms: Arc<AtomicU64>,
    pub played_samples: Arc<AtomicU64>,
}

/// Opens the system default WASAPI/audio output stream backed by an `AudioRing`
/// and publishes a sample-accurate `audio_clock_ms` for tight A/V synchronization.
pub fn open_wasapi_output(
    initial_ms: u64,
    audio_clock_ms: Arc<AtomicU64>,
    audio_clock_active: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    muted: Arc<AtomicBool>,
) -> anyhow::Result<WasapiSink> {
    let host = cpal::default_host();
    let device = host
        .default_output_device()
        .ok_or_else(|| anyhow::anyhow!("No audio output device"))?;

    let default_cfg = device.default_output_config()?;
    let sample_format = default_cfg.sample_format();
    let dst_channels = default_cfg.channels() as usize;
    let dst_rate = default_cfg.sample_rate().0;
    let stream_cfg: cpal::StreamConfig = default_cfg.into();

    let ring = Arc::new(AudioRing::new(dst_rate as usize * dst_channels * 2));
    let ring_reader = ring.clone();
    let paused_reader = paused.clone();
    let muted_reader = muted.clone();
    let played_samples = Arc::new(AtomicU64::new(0));
    let played_cb = played_samples.clone();
    let base_ms = Arc::new(AtomicU64::new(initial_ms));
    let base_ms_cb = base_ms.clone();
    let clock_ms_cb = audio_clock_ms;
    let clock_active_cb = audio_clock_active;
    let samples_per_sec = (dst_rate as u64 * dst_channels as u64).max(1);

    let stream = match sample_format {
        SampleFormat::F32 => device.build_output_stream(
            &stream_cfg,
            move |data: &mut [f32], _| {
                let is_paused = paused_reader.load(Ordering::Relaxed);
                let is_muted = muted_reader.load(Ordering::Relaxed);
                let popped = ring_reader.pop_f32(data, is_paused, is_muted);
                if popped > 0 {
                    let total = played_cb.fetch_add(popped as u64, Ordering::Relaxed) + popped as u64;
                    let ms = base_ms_cb.load(Ordering::Relaxed) + (total * 1000) / samples_per_sec;
                    clock_ms_cb.store(ms, Ordering::Relaxed);
                    clock_active_cb.store(true, Ordering::Relaxed);
                }
            },
            |_| {},
            None,
        )?,
        SampleFormat::I16 => device.build_output_stream(
            &stream_cfg,
            move |data: &mut [i16], _| {
                let is_paused = paused_reader.load(Ordering::Relaxed);
                let is_muted = muted_reader.load(Ordering::Relaxed);
                let mut tmp = vec![0.0f32; data.len()];
                let popped = ring_reader.pop_f32(&mut tmp, is_paused, is_muted);
                for (dst, src) in data.iter_mut().zip(tmp.iter()) {
                    *dst = (src.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
                }
                if popped > 0 {
                    let total = played_cb.fetch_add(popped as u64, Ordering::Relaxed) + popped as u64;
                    let ms = base_ms_cb.load(Ordering::Relaxed) + (total * 1000) / samples_per_sec;
                    clock_ms_cb.store(ms, Ordering::Relaxed);
                    clock_active_cb.store(true, Ordering::Relaxed);
                }
            },
            |_| {},
            None,
        )?,
        SampleFormat::U16 => device.build_output_stream(
            &stream_cfg,
            move |data: &mut [u16], _| {
                let is_paused = paused_reader.load(Ordering::Relaxed);
                let is_muted = muted_reader.load(Ordering::Relaxed);
                let mut tmp = vec![0.0f32; data.len()];
                let popped = ring_reader.pop_f32(&mut tmp, is_paused, is_muted);
                for (dst, src) in data.iter_mut().zip(tmp.iter()) {
                    let norm = (src.clamp(-1.0, 1.0) * 0.5 + 0.5) * u16::MAX as f32;
                    *dst = norm as u16;
                }
                if popped > 0 {
                    let total = played_cb.fetch_add(popped as u64, Ordering::Relaxed) + popped as u64;
                    let ms = base_ms_cb.load(Ordering::Relaxed) + (total * 1000) / samples_per_sec;
                    clock_ms_cb.store(ms, Ordering::Relaxed);
                    clock_active_cb.store(true, Ordering::Relaxed);
                }
            },
            |_| {},
            None,
        )?,
        _ => return Err(anyhow::anyhow!("Unsupported Windows audio output format")),
    };

    stream.play()?;

    Ok(WasapiSink {
        _stream: stream,
        ring,
        dst_channels,
        dst_rate,
        base_ms,
        played_samples,
    })
}

/// Spawns a standalone pure-Rust streaming AAC/MP4 audio decoding + Windows WASAPI playback thread
/// that also publishes a sample-accurate playback clock (`audio_clock_ms`) for tight A/V sync.
#[allow(clippy::too_many_arguments)]
pub fn spawn_audio_thread(
    media_buf: Arc<GrowingMediaBuffer>,
    start_secs: u64,
    audio_clock_ms: Arc<AtomicU64>,
    audio_clock_active: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    muted: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let _ = run_audio_pipeline(
            media_buf,
            start_secs,
            audio_clock_ms,
            audio_clock_active,
            paused,
            muted,
            stop,
        );
    })
}

fn run_audio_pipeline(
    media_buf: Arc<GrowingMediaBuffer>,
    start_secs: u64,
    audio_clock_ms: Arc<AtomicU64>,
    audio_clock_active: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    muted: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
) -> anyhow::Result<()> {
    // Wait until initial MP4 header bytes are buffered before probing
    if !media_buf.wait_for_at_least(32 * 1024, &stop, Duration::from_secs(12)) {
        return Ok(());
    }

    let reader = GrowingMediaReader::new(media_buf, stop.clone());
    let mss = MediaSourceStream::new(Box::new(reader), Default::default());

    let mut hint = Hint::new();
    hint.with_extension("mp4");

    let probed = symphonia::default::get_probe().format(
        &hint,
        mss,
        &FormatOptions::default(),
        &MetadataOptions::default(),
    )?;
    let mut format = probed.format;

    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL && t.codec_params.sample_rate.is_some())
        .ok_or_else(|| anyhow::anyhow!("No audio track found"))?;

    let track_id = track.id;
    let src_rate = track.codec_params.sample_rate.unwrap_or(44_100);
    let src_channels = track
        .codec_params
        .channels
        .map(|c| c.count())
        .unwrap_or(2);

    let mut decoder =
        symphonia::default::get_codecs().make(&track.codec_params, &DecoderOptions::default())?;

    if start_secs > 0 {
        let _ = format.seek(
            SeekMode::Coarse,
            SeekTo::Time {
                time: Time::new(start_secs, 0.0),
                track_id: Some(track_id),
            },
        );
    }

    let host = cpal::default_host();
    let device = host
        .default_output_device()
        .ok_or_else(|| anyhow::anyhow!("No audio output device"))?;

    // Match Windows WASAPI native output format/sample rate (e.g., 48000 Hz stereo)
    let default_cfg = device.default_output_config()?;
    let sample_format = default_cfg.sample_format();
    let dst_channels = default_cfg.channels() as usize;
    let dst_rate = default_cfg.sample_rate().0;
    let stream_cfg: cpal::StreamConfig = default_cfg.into();

    // 3-second PCM buffer prevents audio glitches during chunk fetches
    let ring = Arc::new(AudioRing::new(dst_rate as usize * dst_channels * 3));
    let ring_reader = ring.clone();
    let paused_reader = paused.clone();
    let muted_reader = muted.clone();
    let played_samples = Arc::new(AtomicU64::new(0));
    let played_cb = played_samples.clone();
    let clock_ms_cb = audio_clock_ms.clone();
    let clock_active_cb = audio_clock_active.clone();
    let base_ms = start_secs * 1000;
    let samples_per_sec = (dst_rate as u64 * dst_channels as u64).max(1);

    let stream = match sample_format {
        SampleFormat::F32 => device.build_output_stream(
            &stream_cfg,
            move |data: &mut [f32], _| {
                let is_paused = paused_reader.load(Ordering::Relaxed);
                let is_muted = muted_reader.load(Ordering::Relaxed);
                let popped = ring_reader.pop_f32(data, is_paused, is_muted);
                if popped > 0 {
                    let total = played_cb.fetch_add(popped as u64, Ordering::Relaxed) + popped as u64;
                    let ms = base_ms + (total * 1000) / samples_per_sec;
                    clock_ms_cb.store(ms, Ordering::Relaxed);
                    clock_active_cb.store(true, Ordering::Relaxed);
                }
            },
            |_| {},
            None,
        )?,
        SampleFormat::I16 => device.build_output_stream(
            &stream_cfg,
            move |data: &mut [i16], _| {
                let is_paused = paused_reader.load(Ordering::Relaxed);
                let is_muted = muted_reader.load(Ordering::Relaxed);
                let mut tmp = vec![0.0f32; data.len()];
                let popped = ring_reader.pop_f32(&mut tmp, is_paused, is_muted);
                for (dst, src) in data.iter_mut().zip(tmp.iter()) {
                    *dst = (src.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
                }
                if popped > 0 {
                    let total = played_cb.fetch_add(popped as u64, Ordering::Relaxed) + popped as u64;
                    let ms = base_ms + (total * 1000) / samples_per_sec;
                    clock_ms_cb.store(ms, Ordering::Relaxed);
                    clock_active_cb.store(true, Ordering::Relaxed);
                }
            },
            |_| {},
            None,
        )?,
        SampleFormat::U16 => device.build_output_stream(
            &stream_cfg,
            move |data: &mut [u16], _| {
                let is_paused = paused_reader.load(Ordering::Relaxed);
                let is_muted = muted_reader.load(Ordering::Relaxed);
                let mut tmp = vec![0.0f32; data.len()];
                let popped = ring_reader.pop_f32(&mut tmp, is_paused, is_muted);
                for (dst, src) in data.iter_mut().zip(tmp.iter()) {
                    let norm = (src.clamp(-1.0, 1.0) * 0.5 + 0.5) * u16::MAX as f32;
                    *dst = norm as u16;
                }
                if popped > 0 {
                    let total = played_cb.fetch_add(popped as u64, Ordering::Relaxed) + popped as u64;
                    let ms = base_ms + (total * 1000) / samples_per_sec;
                    clock_ms_cb.store(ms, Ordering::Relaxed);
                    clock_active_cb.store(true, Ordering::Relaxed);
                }
            },
            |_| {},
            None,
        )?,
        _ => return Err(anyhow::anyhow!("Unsupported Windows audio output format")),
    };

    stream.play()?;

    let mut sample_buf: Option<SampleBuffer<f32>> = None;
    let mut adapted = Vec::new();

    while !stop.load(Ordering::Relaxed) {
        if paused.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(20));
            continue;
        }

        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymphoniaError::IoError(_)) => break,
            Err(_) => continue,
        };

        if packet.track_id() != track_id {
            continue;
        }

        match decoder.decode(&packet) {
            Ok(decoded) => {
                let spec = *decoded.spec();
                let cap = decoded.capacity() as u64;
                let sbuf = sample_buf.get_or_insert_with(|| SampleBuffer::<f32>::new(cap, spec));
                sbuf.copy_interleaved_ref(decoded);
                let pkt_rate = spec.rate.max(1);
                let pkt_ch = spec.channels.count().max(1);
                adapt_pcm(
                    sbuf.samples(),
                    if pkt_ch > 0 { pkt_ch } else { src_channels },
                    if pkt_rate > 0 { pkt_rate } else { src_rate },
                    dst_channels,
                    dst_rate,
                    &mut adapted,
                );
                ring.push_slice(&adapted, &stop);
            }
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(_) => break,
        }
    }

    drop(stream);
    Ok(())
}
