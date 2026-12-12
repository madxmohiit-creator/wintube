use std::collections::VecDeque;
use std::io::Cursor;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::{FormatOptions, SeekMode, SeekTo};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;

/// Pure-Rust bounded PCM audio ring buffer written from scratch.
struct AudioRing {
    buf: Mutex<VecDeque<f32>>,
    capacity: usize,
}

impl AudioRing {
    fn new(capacity: usize) -> Self {
        Self {
            buf: Mutex::new(VecDeque::with_capacity(capacity)),
            capacity,
        }
    }

    fn push_slice(&self, samples: &[f32], stop: &AtomicBool) {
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
            std::thread::sleep(Duration::from_millis(4));
        }
    }

    fn pop_into(&self, out: &mut [f32], paused: bool, muted: bool) {
        if paused {
            out.fill(0.0);
            return;
        }
        if let Ok(mut guard) = self.buf.lock() {
            for sample in out.iter_mut() {
                let v = guard.pop_front().unwrap_or(0.0);
                *sample = if muted { 0.0 } else { v };
            }
        } else {
            out.fill(0.0);
        }
    }
}

/// Spawns a standalone pure-Rust AAC/MP4 audio decoding + Windows WASAPI playback thread.
pub fn spawn_audio_thread(
    media_bytes: Arc<Vec<u8>>,
    start_secs: u64,
    paused: Arc<AtomicBool>,
    muted: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let _ = run_audio_pipeline(media_bytes, start_secs, paused, muted, stop);
    })
}

fn run_audio_pipeline(
    media_bytes: Arc<Vec<u8>>,
    start_secs: u64,
    paused: Arc<AtomicBool>,
    muted: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
) -> anyhow::Result<()> {
    let cursor = Cursor::new((*media_bytes).clone());
    let mss = MediaSourceStream::new(Box::new(cursor), Default::default());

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
    let sample_rate = track.codec_params.sample_rate.unwrap_or(44_100);
    let channels = track
        .codec_params
        .channels
        .map(|c| c.count() as u16)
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

    let config = cpal::StreamConfig {
        channels,
        sample_rate: cpal::SampleRate(sample_rate),
        buffer_size: cpal::BufferSize::Default,
    };

    let ring = Arc::new(AudioRing::new(sample_rate as usize * channels as usize * 2));
    let ring_reader = ring.clone();
    let paused_reader = paused.clone();
    let muted_reader = muted.clone();

    let stream = device.build_output_stream(
        &config,
        move |data: &mut [f32], _| {
            let is_paused = paused_reader.load(Ordering::Relaxed);
            let is_muted = muted_reader.load(Ordering::Relaxed);
            ring_reader.pop_into(data, is_paused, is_muted);
        },
        |_| {},
        None,
    )?;

    stream.play()?;

    let mut sample_buf: Option<SampleBuffer<f32>> = None;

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
                ring.push_slice(sbuf.samples(), &stop);
            }
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(_) => break,
        }
    }

    drop(stream);
    Ok(())
}
