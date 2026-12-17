use std::collections::VecDeque;
use std::f64::consts::PI;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, Stream, StreamConfig};
use parking_lot::Mutex;

const MAX_RING_SAMPLES: usize = 96_000; // ~1.0s stereo @ 48 kHz

/// 5-Band EQ presets (dB gains at 60 Hz, 230 Hz, 910 Hz, 3.6 kHz, 12 kHz)
const EQ_FREQS: [f64; 5] = [60.0, 230.0, 910.0, 3600.0, 12000.0];
const EQ_PRESET_GAINS: [[f64; 5]; 5] = [
    [0.0, 0.0, 0.0, 0.0, 0.0],    // 0: Flat
    [6.0, 3.5, 0.0, 1.0, 2.0],    // 1: Bass Boost
    [-2.5, 1.5, 4.0, 3.0, -1.0],  // 2: Vocal / Podcast
    [4.5, 1.5, -0.5, 2.5, 3.5],   // 3: Cinema
    [-4.0, 1.0, 3.0, 1.0, -3.5],  // 4: Night Mode
];

#[derive(Clone, Copy, Default)]
struct BiquadCoeffs {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
}

impl BiquadCoeffs {
    fn peaking(sample_rate: f64, freq: f64, q: f64, gain_db: f64) -> Self {
        if gain_db.abs() < 0.05 || freq >= sample_rate * 0.45 {
            return Self {
                b0: 1.0,
                b1: 0.0,
                b2: 0.0,
                a1: 0.0,
                a2: 0.0,
            };
        }
        let a = 10.0_f64.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * freq / sample_rate;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / (2.0 * q);

        let b0 = 1.0 + alpha * a;
        let b1 = -2.0 * cos_w0;
        let b2 = 1.0 - alpha * a;
        let a0 = 1.0 + alpha / a;
        let a1 = -2.0 * cos_w0;
        let a2 = 1.0 - alpha / a;

        Self {
            b0: (b0 / a0) as f32,
            b1: (b1 / a0) as f32,
            b2: (b2 / a0) as f32,
            a1: (a1 / a0) as f32,
            a2: (a2 / a0) as f32,
        }
    }
}

#[derive(Clone, Copy, Default)]
struct BiquadState {
    z1: f32,
    z2: f32,
}

impl BiquadState {
    #[inline]
    fn process(&mut self, x: f32, c: BiquadCoeffs) -> f32 {
        let y = c.b0 * x + self.z1;
        self.z1 = c.b1 * x - c.a1 * y + self.z2;
        self.z2 = c.b2 * x - c.a2 * y;
        y
    }
}

/// Real-time Pure-Rust 5-Band Biquad EQ + Adaptive RMS Loudness Normalizer + Soft Limiter.
pub struct AudioDspProcessor {
    sample_rate: u32,
    channels: usize,
    active_preset: u8,
    coeffs: [BiquadCoeffs; 5],
    states: Vec<[BiquadState; 5]>,
    rms_env: f32,
    gain_smooth: f32,
}

impl AudioDspProcessor {
    pub fn new(sample_rate: u32, channels: usize) -> Self {
        let ch = channels.max(1);
        let mut p = Self {
            sample_rate: sample_rate.max(8_000),
            channels: ch,
            active_preset: 0,
            coeffs: [BiquadCoeffs::default(); 5],
            states: vec![[BiquadState::default(); 5]; ch],
            rms_env: 0.14,
            gain_smooth: 1.0,
        };
        p.rebuild_coeffs(0);
        p
    }

    fn rebuild_coeffs(&mut self, preset: u8) {
        let idx = (preset as usize).min(EQ_PRESET_GAINS.len() - 1);
        self.active_preset = idx as u8;
        let gains = EQ_PRESET_GAINS[idx];
        let sr = self.sample_rate as f64;
        for (i, (&freq, &db)) in EQ_FREQS.iter().zip(gains.iter()).enumerate() {
            let q = if i == 0 || i == 4 { 0.8 } else { 1.1 };
            self.coeffs[i] = BiquadCoeffs::peaking(sr, freq, q, db);
        }
    }

    pub fn process_in_place(&mut self, buf: &mut [f32], eq_preset: u8, loudness_norm: bool) {
        let clamped_preset = eq_preset.min((EQ_PRESET_GAINS.len() - 1) as u8);
        if clamped_preset != self.active_preset {
            self.rebuild_coeffs(clamped_preset);
        }
        let apply_eq = clamped_preset != 0;
        let night_mode = clamped_preset == 4;
        if !apply_eq && !loudness_norm {
            return;
        }

        let ch = self.channels;
        if buf.len() < ch {
            return;
        }

        // 1. 5-band biquad EQ
        if apply_eq {
            let coeffs = self.coeffs;
            for frame in buf.chunks_exact_mut(ch) {
                for (c, sample) in frame.iter_mut().enumerate() {
                    let mut x = *sample;
                    let st = &mut self.states[c];
                    for b in 0..5 {
                        x = st[b].process(x, coeffs[b]);
                    }
                    *sample = x;
                }
            }
        }

        // 2. Adaptive RMS Loudness Normalization (also active gently in Night Mode)
        if loudness_norm || night_mode {
            let sum_sq: f32 = buf.iter().map(|s| s * s).sum();
            let block_rms = (sum_sq / (buf.len().max(1) as f32)).sqrt();
            // Only track non-silent audio so silence doesn't pump noise floor
            if block_rms > 0.004 {
                self.rms_env = self.rms_env * 0.92 + block_rms * 0.08;
            }
            let target_rms = if night_mode { 0.14 } else { 0.18 };
            let max_boost = if night_mode { 2.2 } else { 2.8 };
            let desired_gain = (target_rms / self.rms_env.max(0.025)).clamp(0.45, max_boost);
            let alpha = if desired_gain < self.gain_smooth {
                0.28
            } else {
                0.04
            };
            self.gain_smooth += (desired_gain - self.gain_smooth) * alpha;

            let g = self.gain_smooth;
            for s in buf.iter_mut() {
                let v = *s * g;
                // Gentle tanh soft-clipping limiter prevents harsh digital distortion
                *s = if v.abs() > 0.85 {
                    v.signum() * (0.85 + 0.15 * ((v.abs() - 0.85) / 0.15).tanh())
                } else {
                    v
                };
            }
        } else {
            // Soft peak safety after EQ boost
            for s in buf.iter_mut() {
                if s.abs() > 0.92 {
                    *s = s.signum() * (0.92 + 0.08 * ((s.abs() - 0.92) / 0.08).tanh());
                }
            }
        }
    }
}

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
    eq_preset: Arc<AtomicU8>,
    loudness_norm: Arc<AtomicBool>,
    dsp: Arc<Mutex<AudioDspProcessor>>,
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

            let eq = self.eq_preset.load(Ordering::Relaxed);
            let norm = self.loudness_norm.load(Ordering::Relaxed);
            if eq != 0 || norm {
                if let Some(mut dsp) = self.dsp.try_lock() {
                    dsp.process_in_place(&mut out[..got], eq, norm);
                }
            }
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
    eq_preset: Arc<AtomicU8>,
    loudness_norm: Arc<AtomicBool>,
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
    let dsp = Arc::new(Mutex::new(AudioDspProcessor::new(dst_rate, dst_channels)));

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
        eq_preset,
        loudness_norm,
        dsp,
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
