use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, Stream, StreamConfig};
use parking_lot::Mutex;

const MAX_RING_SAMPLES: usize = 96_000; // ~1.0s stereo @ 48 kHz

pub struct AudioRing {
    buf: Mutex<VecDeque<f32>>,
}

impl AudioRing {
    pub fn new() -> Self {
        Self {
            buf: Mutex::new(VecDeque::with_capacity(MAX_RING_SAMPLES)),
        }
    }

    pub fn push_slice(&self, samples: &[f32], stop: &AtomicBool) {
        let mut offset = 0;
        while offset < samples.len() && !stop.load(Ordering::Relaxed) {
            let taken = {
                let mut q = self.buf.lock();
                let avail = MAX_RING_SAMPLES.saturating_sub(q.len());
                if avail > 0 {
                    let take = avail.min(samples.len() - offset);
                    q.extend(&samples[offset..offset + take]);
                    offset += take;
                    take
                } else {
                    0
                }
            };
            if taken == 0 {
                std::thread::sleep(Duration::from_millis(6));
            }
        }
    }

    pub fn pop_into(&self, dst: &mut [f32]) -> usize {
        let mut q = self.buf.lock();
        let n = dst.len().min(q.len());
        for slot in dst.iter_mut().take(n) {
            *slot = q.pop_front().unwrap_or(0.0);
        }
        n
    }

    pub fn len(&self) -> usize {
        self.buf.lock().len()
    }

    pub fn clear(&self) {
        self.buf.lock().clear();
    }
}

pub struct WasapiSink {
    pub _stream: Stream,
    pub ring: Arc<AudioRing>,
    pub clock_accum_us: Arc<AtomicU64>,
    pub base_ms: Arc<AtomicU64>,
    pub dst_rate: u32,
    pub dst_channels: usize,
}

#[derive(Clone)]
struct CallbackCtx {
    ring: Arc<AudioRing>,
    clock_accum_us: Arc<AtomicU64>,
    base_ms: Arc<AtomicU64>,
    clock_ms: Arc<AtomicU64>,
    clock_active: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    muted: Arc<AtomicBool>,
    volume_bits: Arc<AtomicU32>,
    speed_bits: Arc<AtomicU32>,
    dst_channels: u64,
    dst_rate: u64,
}

impl CallbackCtx {
    fn fill_f32(&self, out: &mut [f32]) {
        if self.paused.load(Ordering::Relaxed) {
            out.fill(0.0);
            return;
        }
        let got = self.ring.pop_into(out);
        if got < out.len() {
            out[got..].fill(0.0);
        }
        if got > 0 {
            let frames = (got as u64) / self.dst_channels.max(1);
            let speed = f32::from_bits(self.speed_bits.load(Ordering::Relaxed)).clamp(0.5, 2.0) as f64;
            let delta_us = ((frames as f64) * 1_000_000.0 * speed / (self.dst_rate.max(1) as f64)) as u64;
            let total_us = self.clock_accum_us.fetch_add(delta_us, Ordering::Relaxed) + delta_us;
            let elapsed_ms = total_us / 1_000;
            self.clock_ms
                .store(self.base_ms.load(Ordering::Relaxed) + elapsed_ms, Ordering::Relaxed);
            self.clock_active.store(true, Ordering::Release);
        }
        if self.muted.load(Ordering::Relaxed) {
            out.fill(0.0);
        } else {
            let vol = f32::from_bits(self.volume_bits.load(Ordering::Relaxed)).clamp(0.0, 1.0);
            if (vol - 1.0).abs() > 0.002 {
                for s in out.iter_mut() {
                    *s *= vol;
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn open_wasapi_output(
    base_ms_init: u64,
    audio_clock_ms: Arc<AtomicU64>,
    audio_clock_active: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    muted: Arc<AtomicBool>,
    volume_bits: Arc<AtomicU32>,
    speed_bits: Arc<AtomicU32>,
) -> Result<WasapiSink> {
    let host = cpal::default_host();
    let device = host
        .default_output_device()
        .ok_or_else(|| anyhow!("No audio output device available"))?;
    let supported = device
        .default_output_config()
        .map_err(|e| anyhow!("Audio output config error: {e}"))?;

    let sample_format = supported.sample_format();
    let config: StreamConfig = supported.into();
    let dst_rate = config.sample_rate.0.max(8_000);
    let dst_channels = (config.channels as usize).max(1);

    let ring = Arc::new(AudioRing::new());
    let clock_accum_us = Arc::new(AtomicU64::new(0));
    let base_ms = Arc::new(AtomicU64::new(base_ms_init));

    let ctx = CallbackCtx {
        ring: ring.clone(),
        clock_accum_us: clock_accum_us.clone(),
        base_ms: base_ms.clone(),
        clock_ms: audio_clock_ms,
        clock_active: audio_clock_active,
        paused,
        muted,
        volume_bits,
        speed_bits,
        dst_channels: dst_channels as u64,
        dst_rate: dst_rate as u64,
    };

    let err_fn = |_err| {};
    let stream = match sample_format {
        SampleFormat::F32 => device.build_output_stream(
            &config,
            move |data: &mut [f32], _| ctx.fill_f32(data),
            err_fn,
            None,
        )?,
        SampleFormat::I16 => {
            let mut scratch = Vec::with_capacity(4096);
            device.build_output_stream(
                &config,
                move |data: &mut [i16], _| {
                    scratch.resize(data.len(), 0.0);
                    ctx.fill_f32(&mut scratch);
                    for (d, &s) in data.iter_mut().zip(scratch.iter()) {
                        *d = (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
                    }
                },
                err_fn,
                None,
            )?
        }
        SampleFormat::U16 => {
            let mut scratch = Vec::with_capacity(4096);
            device.build_output_stream(
                &config,
                move |data: &mut [u16], _| {
                    scratch.resize(data.len(), 0.0);
                    ctx.fill_f32(&mut scratch);
                    for (d, &s) in data.iter_mut().zip(scratch.iter()) {
                        *d = (((s.clamp(-1.0, 1.0) + 1.0) * 0.5) * u16::MAX as f32) as u16;
                    }
                },
                err_fn,
                None,
            )?
        }
        other => return Err(anyhow!("Unsupported audio format: {other:?}")),
    };

    stream.play()?;
    Ok(WasapiSink {
        _stream: stream,
        ring,
        clock_accum_us,
        base_ms,
        dst_rate,
        dst_channels,
    })
}

/// Converts interleaved float PCM from `(src_ch, src_rate)` to `(dst_ch, dst_rate)` in-place.
pub fn adapt_pcm(
    src: &[f32],
    src_ch: usize,
    src_rate: u32,
    dst_ch: usize,
    dst_rate: u32,
    out: &mut Vec<f32>,
) {
    out.clear();
    if src.is_empty() || src_ch == 0 || dst_ch == 0 {
        return;
    }

    let src_frames = src.len() / src_ch;
    if src_frames == 0 {
        return;
    }

    if src_rate == dst_rate && src_ch == dst_ch {
        out.extend_from_slice(src);
        return;
    }

    let ratio = src_rate as f64 / dst_rate as f64;
    let dst_frames = ((src_frames as f64) / ratio).round().max(1.0) as usize;
    out.reserve(dst_frames * dst_ch);

    let max_idx = src_frames - 1;
    for i in 0..dst_frames {
        let pos = (i as f64) * ratio;
        let idx0 = (pos as usize).min(max_idx);
        let idx1 = (idx0 + 1).min(max_idx);
        let frac = (pos - idx0 as f64) as f32;

        for c in 0..dst_ch {
            let sc = c.min(src_ch - 1);
            let s0 = src[idx0 * src_ch + sc];
            let s1 = src[idx1 * src_ch + sc];
            out.push(s0 + (s1 - s0) * frac);
        }
    }
}
