use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::sync::Arc;

use anyhow::{anyhow, Result};

use crate::player::proxy::{RegisteredStream, BLOCK_SIZE};

pub trait RandomAccessSource: Send {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize>;
    fn total_len(&self) -> Option<u64>;

    fn read_exact_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<()> {
        let mut done = 0usize;
        while done < buf.len() {
            let n = self.read_at(offset + done as u64, &mut buf[done..])?;
            if n == 0 {
                return Err(anyhow!("Unexpected EOF at offset {}", offset + done as u64));
            }
            done += n;
        }
        Ok(())
    }

    fn read_vec_at(&mut self, offset: u64, len: usize) -> Result<Vec<u8>> {
        let mut out = vec![0u8; len];
        self.read_exact_at(offset, &mut out)?;
        Ok(out)
    }
}

pub struct FileByteSource {
    file: File,
    len: u64,
}

impl FileByteSource {
    pub fn open(path: &str) -> Result<Self> {
        let file = File::open(path)?;
        let len = file.metadata()?.len();
        Ok(Self { file, len })
    }
}

impl RandomAccessSource for FileByteSource {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize> {
        if offset >= self.len {
            return Ok(0);
        }
        self.file.seek(SeekFrom::Start(offset))?;
        let n = self.file.read(buf)?;
        Ok(n)
    }

    fn total_len(&self) -> Option<u64> {
        Some(self.len)
    }
}

pub struct ProxyByteSource {
    stream: Arc<RegisteredStream>,
    rt: tokio::runtime::Handle,
}

impl ProxyByteSource {
    pub fn new(stream: Arc<RegisteredStream>, rt: tokio::runtime::Handle) -> Self {
        Self { stream, rt }
    }
}

impl RandomAccessSource for ProxyByteSource {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if let Some(total) = self.stream.total_len() {
            if offset >= total {
                return Ok(0);
            }
        }

        let block_idx = offset / BLOCK_SIZE;
        let rel = (offset % BLOCK_SIZE) as usize;

        let block = if let Some(hit) = self.stream.get_cached_block(block_idx) {
            hit
        } else {
            let s = self.stream.clone();
            self.rt.block_on(async move { s.read_block(block_idx).await })?
        };

        // Trigger async lookahead prefetch without blocking the decode thread
        let s_pre = self.stream.clone();
        self.rt.spawn(async move {
            s_pre.trigger_prefetch(block_idx);
        });

        if rel >= block.len() {
            return Ok(0);
        }
        let n = buf.len().min(block.len() - rel);
        buf[..n].copy_from_slice(&block[rel..rel + n]);
        Ok(n)
    }

    fn total_len(&self) -> Option<u64> {
        self.stream.total_len()
    }
}

#[derive(Debug, Clone)]
pub struct DemuxedSample {
    pub annex_b: Vec<u8>,
    pub pts_100ns: i64,
    pub dur_100ns: i64,
    pub is_keyframe: bool,
}

#[derive(Debug, Clone)]
struct SidxEntry {
    offset: u64,
    size: u64,
    start_time: u64,
    duration: u64,
}

#[derive(Debug, Clone)]
struct SampleRef {
    offset: u64,
    size: u32,
    pts_ticks: i64,
    dur_ticks: u32,
    is_keyframe: bool,
}

#[derive(Debug, Clone, Default)]
struct TrexDefaults {
    track_id: u32,
    default_sample_duration: u32,
    default_sample_size: u32,
    default_sample_flags: u32,
}

enum DemuxMode {
    Fragmented {
        sidx: Vec<SidxEntry>,
        sidx_timescale: u32,
        next_box_offset: u64,
        next_sidx_idx: usize,
        cur_fragment: Vec<SampleRef>,
        cur_sample_idx: usize,
        running_dts: i64,
    },
    Progressive {
        samples: Vec<SampleRef>,
        cur_idx: usize,
    },
}

pub struct Mp4H264Demuxer {
    source: Box<dyn RandomAccessSource>,
    pub width: u32,
    pub height: u32,
    pub timescale: u32,
    pub duration_secs: f64,
    track_id: u32,
    nal_length_size: usize,
    sps_pps_annex_b: Vec<u8>,
    trex: TrexDefaults,
    mode: DemuxMode,
    need_sps_pps: bool,
}

impl Mp4H264Demuxer {
    pub fn open(mut source: Box<dyn RandomAccessSource>) -> Result<Self> {
        let mut cursor: u64 = 0;
        let mut moov_bytes: Option<Vec<u8>> = None;
        let mut sidx_entries: Vec<SidxEntry> = Vec::new();
        let mut sidx_timescale: u32 = 0;
        let mut first_moof_offset: Option<u64> = None;

        // Scan top-level boxes until we have `moov` (and optional `sidx` immediately after it)
        for _ in 0..64 {
            let Some((box_type, header_size, box_size)) = read_box_header(&mut *source, cursor)?
            else {
                break;
            };
            let box_end = cursor.saturating_add(box_size);

            match &box_type {
                b"moov" => {
                    let payload_len = box_size.saturating_sub(header_size) as usize;
                    if payload_len > 32 * 1024 * 1024 {
                        return Err(anyhow!("moov box too large ({payload_len} bytes)"));
                    }
                    moov_bytes = Some(source.read_vec_at(cursor + header_size, payload_len)?);
                }
                b"sidx" => {
                    let payload_len = box_size.saturating_sub(header_size) as usize;
                    if payload_len <= 4 * 1024 * 1024 {
                        let sidx_data = source.read_vec_at(cursor + header_size, payload_len)?;
                        if let Some((ts, entries)) = parse_sidx(&sidx_data, box_end) {
                            sidx_timescale = ts;
                            sidx_entries = entries;
                        }
                    }
                    if moov_bytes.is_some() {
                        first_moof_offset = Some(box_end);
                        break;
                    }
                }
                b"moof" => {
                    first_moof_offset = Some(cursor);
                    if moov_bytes.is_some() {
                        break;
                    }
                }
                b"mdat" => {
                    // Progressive MP4 with mdat before moov? Keep scanning for moov if missing;
                    // if moov already found and no mvex/sidx, break cleanly after scanning.
                    if moov_bytes.is_some() {
                        break;
                    }
                }
                _ => {}
            }

            if box_end <= cursor {
                break;
            }
            cursor = box_end;
        }

        let moov = moov_bytes.ok_or_else(|| anyhow!("No MP4 moov box found"))?;
        let parsed = parse_moov(&moov)?;

        let mut duration_secs = parsed.duration_secs;
        if duration_secs <= 0.1 && !sidx_entries.is_empty() && sidx_timescale > 0 {
            let total_sidx: u64 = sidx_entries.iter().map(|e| e.duration).sum();
            duration_secs = total_sidx as f64 / sidx_timescale as f64;
        }

        let mut sps_pps_annex_b = Vec::new();
        for sps in &parsed.sps {
            sps_pps_annex_b.extend_from_slice(&[0, 0, 0, 1]);
            sps_pps_annex_b.extend_from_slice(sps);
        }
        for pps in &parsed.pps {
            sps_pps_annex_b.extend_from_slice(&[0, 0, 0, 1]);
            sps_pps_annex_b.extend_from_slice(pps);
        }

        let mode = if !parsed.progressive_samples.is_empty() {
            if duration_secs <= 0.1 && parsed.timescale > 0 {
                let last_end: i64 = parsed
                    .progressive_samples
                    .iter()
                    .map(|s| s.pts_ticks + s.dur_ticks as i64)
                    .max()
                    .unwrap_or(0);
                duration_secs = last_end as f64 / parsed.timescale as f64;
            }
            DemuxMode::Progressive {
                samples: parsed.progressive_samples,
                cur_idx: 0,
            }
        } else {
            let start_off = sidx_entries
                .first()
                .map(|e| e.offset)
                .or(first_moof_offset)
                .unwrap_or(cursor);
            DemuxMode::Fragmented {
                sidx: sidx_entries,
                sidx_timescale,
                next_box_offset: start_off,
                next_sidx_idx: 0,
                cur_fragment: Vec::new(),
                cur_sample_idx: 0,
                running_dts: 0,
            }
        };

        Ok(Self {
            source,
            width: parsed.width,
            height: parsed.height,
            timescale: parsed.timescale.max(1),
            duration_secs: duration_secs.max(1.0),
            track_id: parsed.track_id,
            nal_length_size: parsed.nal_length_size.clamp(1, 4),
            sps_pps_annex_b,
            trex: parsed.trex,
            mode,
            need_sps_pps: true,
        })
    }

    pub fn seek_to_ms(&mut self, target_ms: u64) -> Result<()> {
        self.need_sps_pps = true;
        let ts = self.timescale as u64;

        match &mut self.mode {
            DemuxMode::Progressive { samples, cur_idx } => {
                let target_ticks = ((target_ms as u128 * ts as u128) / 1000) as i64;
                let mut best_key = 0usize;
                for (i, s) in samples.iter().enumerate() {
                    if s.is_keyframe && s.pts_ticks <= target_ticks {
                        best_key = i;
                    }
                    if s.pts_ticks > target_ticks {
                        break;
                    }
                }
                *cur_idx = best_key;
            }
            DemuxMode::Fragmented {
                sidx,
                sidx_timescale,
                next_box_offset,
                next_sidx_idx,
                cur_fragment,
                cur_sample_idx,
                running_dts,
            } => {
                cur_fragment.clear();
                *cur_sample_idx = 0;

                if !sidx.is_empty() && *sidx_timescale > 0 {
                    let target_sidx_ticks =
                        ((target_ms as u128 * (*sidx_timescale as u128)) / 1000) as u64;
                    let mut chosen = 0usize;
                    for (i, e) in sidx.iter().enumerate() {
                        if e.start_time <= target_sidx_ticks {
                            chosen = i;
                        } else {
                            break;
                        }
                    }
                    *next_sidx_idx = chosen;
                    *next_box_offset = sidx[chosen].offset;
                    *running_dts = ((sidx[chosen].start_time as u128 * ts as u128)
                        / (*sidx_timescale as u128)) as i64;
                } else if target_ms == 0 {
                    *running_dts = 0;
                }
            }
        }
        Ok(())
    }

    pub fn next_sample(&mut self) -> Result<Option<DemuxedSample>> {
        let sref = match self.pop_next_sample_ref()? {
            Some(r) => r,
            None => return Ok(None),
        };

        if sref.size == 0 || sref.size > 32 * 1024 * 1024 {
            return self.next_sample();
        }

        let raw = self.source.read_vec_at(sref.offset, sref.size as usize)?;
        let prepend_params = self.need_sps_pps || sref.is_keyframe;
        if prepend_params {
            self.need_sps_pps = false;
        }

        let annex_b = avcc_to_annex_b(
            &raw,
            self.nal_length_size,
            if prepend_params {
                &self.sps_pps_annex_b
            } else {
                &[]
            },
        );

        let ts = self.timescale.max(1) as i128;
        let pts_100ns = ((sref.pts_ticks.max(0) as i128 * 10_000_000) / ts) as i64;
        let dur_100ns = ((sref.dur_ticks.max(1) as i128 * 10_000_000) / ts) as i64;

        Ok(Some(DemuxedSample {
            annex_b,
            pts_100ns,
            dur_100ns,
            is_keyframe: sref.is_keyframe,
        }))
    }

    fn pop_next_sample_ref(&mut self) -> Result<Option<SampleRef>> {
        match &mut self.mode {
            DemuxMode::Progressive { samples, cur_idx } => {
                if *cur_idx >= samples.len() {
                    return Ok(None);
                }
                let r = samples[*cur_idx].clone();
                *cur_idx += 1;
                Ok(Some(r))
            }
            DemuxMode::Fragmented {
                sidx,
                next_box_offset,
                next_sidx_idx,
                cur_fragment,
                cur_sample_idx,
                running_dts,
                ..
            } => loop {
                if *cur_sample_idx < cur_fragment.len() {
                    let r = cur_fragment[*cur_sample_idx].clone();
                    *cur_sample_idx += 1;
                    return Ok(Some(r));
                }

                cur_fragment.clear();
                *cur_sample_idx = 0;

                // Load next moof + mdat fragment
                let mut cursor = *next_box_offset;
                if !sidx.is_empty() {
                    if *next_sidx_idx >= sidx.len() {
                        return Ok(None);
                    }
                    cursor = sidx[*next_sidx_idx].offset;
                    *next_sidx_idx += 1;
                }

                let mut found_moof: Option<(u64, Vec<u8>)> = None;
                let mut mdat_payload_offset: Option<u64> = None;
                let mut scanned = 0u32;

                while scanned < 32 {
                    scanned += 1;
                    let Some((box_type, header_size, box_size)) =
                        read_box_header(&mut *self.source, cursor)?
                    else {
                        return Ok(None);
                    };
                    let box_end = cursor.saturating_add(box_size);
                    if box_end <= cursor {
                        return Ok(None);
                    }

                    match &box_type {
                        b"moof" => {
                            let payload_len = box_size.saturating_sub(header_size) as usize;
                            if payload_len > 8 * 1024 * 1024 {
                                return Err(anyhow!("moof too large ({payload_len} bytes)"));
                            }
                            let bytes =
                                self.source.read_vec_at(cursor + header_size, payload_len)?;
                            found_moof = Some((cursor, bytes));
                            cursor = box_end;
                        }
                        b"mdat" => {
                            mdat_payload_offset = Some(cursor + header_size);
                            *next_box_offset = box_end;
                            break;
                        }
                        _ => {
                            cursor = box_end;
                        }
                    }
                }

                let Some((moof_start, moof_data)) = found_moof else {
                    if sidx.is_empty() {
                        return Ok(None);
                    }
                    continue;
                };

                let parsed_samples = parse_moof_samples(
                    &moof_data,
                    moof_start,
                    mdat_payload_offset.unwrap_or(moof_start),
                    self.track_id,
                    &self.trex,
                    running_dts,
                );
                if parsed_samples.is_empty() {
                    if sidx.is_empty() && *next_box_offset <= moof_start {
                        return Ok(None);
                    }
                    continue;
                }

                *cur_fragment = parsed_samples;
            },
        }
    }
}

fn avcc_to_annex_b(raw: &[u8], nal_len_size: usize, prefix_sps_pps: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(prefix_sps_pps.len() + raw.len() + 32);
    if !prefix_sps_pps.is_empty() {
        out.extend_from_slice(prefix_sps_pps);
    }

    let mut pos = 0usize;
    while pos + nal_len_size <= raw.len() {
        let mut nal_len = 0usize;
        for i in 0..nal_len_size {
            nal_len = (nal_len << 8) | (raw[pos + i] as usize);
        }
        pos += nal_len_size;
        if nal_len == 0 || pos + nal_len > raw.len() {
            break;
        }
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(&raw[pos..pos + nal_len]);
        pos += nal_len;
    }

    if out.is_empty() && !raw.is_empty() {
        out.extend_from_slice(raw);
    }
    out
}

fn read_box_header(
    source: &mut dyn RandomAccessSource,
    offset: u64,
) -> Result<Option<([u8; 4], u64, u64)>> {
    if let Some(total) = source.total_len() {
        if offset + 8 > total {
            return Ok(None);
        }
    }
    let mut hdr = [0u8; 8];
    let mut done = 0usize;
    while done < 8 {
        let n = source.read_at(offset + done as u64, &mut hdr[done..])?;
        if n == 0 {
            return Ok(None);
        }
        done += n;
    }

    let size32 = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as u64;
    let box_type = [hdr[4], hdr[5], hdr[6], hdr[7]];

    if size32 == 1 {
        let mut ext = [0u8; 8];
        source.read_exact_at(offset + 8, &mut ext)?;
        let size64 = u64::from_be_bytes(ext);
        Ok(Some((box_type, 16, size64)))
    } else if size32 == 0 {
        let rem = source
            .total_len()
            .map(|t| t.saturating_sub(offset))
            .unwrap_or(0);
        if rem < 8 {
            return Ok(None);
        }
        Ok(Some((box_type, 8, rem)))
    } else if size32 < 8 {
        Ok(None)
    } else {
        Ok(Some((box_type, 8, size32)))
    }
}

fn iter_boxes(data: &[u8]) -> Vec<([u8; 4], &[u8])> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos + 8 <= data.len() {
        let size32 = u32::from_be_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]])
            as usize;
        let btype = [data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]];
        let (hdr_len, total_len) = if size32 == 1 && pos + 16 <= data.len() {
            let s64 = u64::from_be_bytes([
                data[pos + 8],
                data[pos + 9],
                data[pos + 10],
                data[pos + 11],
                data[pos + 12],
                data[pos + 13],
                data[pos + 14],
                data[pos + 15],
            ]) as usize;
            (16, s64)
        } else if size32 == 0 {
            (8, data.len() - pos)
        } else {
            (8, size32)
        };
        if total_len < hdr_len || pos + total_len > data.len() {
            break;
        }
        out.push((btype, &data[pos + hdr_len..pos + total_len]));
        pos += total_len;
    }
    out
}

fn be_u16(b: &[u8], off: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*b.get(off)?, *b.get(off + 1)?]))
}

fn be_u32(b: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_be_bytes([
        *b.get(off)?,
        *b.get(off + 1)?,
        *b.get(off + 2)?,
        *b.get(off + 3)?,
    ]))
}

fn be_i32(b: &[u8], off: usize) -> Option<i32> {
    Some(i32::from_be_bytes([
        *b.get(off)?,
        *b.get(off + 1)?,
        *b.get(off + 2)?,
        *b.get(off + 3)?,
    ]))
}

fn be_u64(b: &[u8], off: usize) -> Option<u64> {
    Some(u64::from_be_bytes([
        *b.get(off)?,
        *b.get(off + 1)?,
        *b.get(off + 2)?,
        *b.get(off + 3)?,
        *b.get(off + 4)?,
        *b.get(off + 5)?,
        *b.get(off + 6)?,
        *b.get(off + 7)?,
    ]))
}

fn parse_sidx(data: &[u8], sidx_box_end: u64) -> Option<(u32, Vec<SidxEntry>)> {
    let version = *data.first()?;
    let timescale = be_u32(data, 8)?;
    if timescale == 0 {
        return None;
    }

    let (mut cur_time, first_offset, mut pos) = if version == 0 {
        (be_u32(data, 12)? as u64, be_u32(data, 16)? as u64, 20usize)
    } else {
        (be_u64(data, 12)?, be_u64(data, 20)?, 28usize)
    };

    let ref_count = be_u16(data, pos + 2)? as usize;
    pos += 4;

    let mut cur_offset = sidx_box_end.saturating_add(first_offset);
    let mut entries = Vec::with_capacity(ref_count);

    for _ in 0..ref_count {
        if pos + 12 > data.len() {
            break;
        }
        let word0 = be_u32(data, pos)?;
        let ref_type = (word0 >> 31) & 1;
        let ref_size = (word0 & 0x7FFF_FFFF) as u64;
        let sub_dur = be_u32(data, pos + 4)? as u64;
        pos += 12;

        if ref_type == 0 {
            entries.push(SidxEntry {
                offset: cur_offset,
                size: ref_size,
                start_time: cur_time,
                duration: sub_dur,
            });
        }
        cur_offset = cur_offset.saturating_add(ref_size);
        cur_time = cur_time.saturating_add(sub_dur);
    }

    Some((timescale, entries))
}

struct ParsedMoov {
    track_id: u32,
    width: u32,
    height: u32,
    timescale: u32,
    duration_secs: f64,
    nal_length_size: usize,
    sps: Vec<Vec<u8>>,
    pps: Vec<Vec<u8>>,
    trex: TrexDefaults,
    progressive_samples: Vec<SampleRef>,
}

fn parse_moov(moov: &[u8]) -> Result<ParsedMoov> {
    let mut mvhd_dur_secs = 0.0f64;
    let mut trex_list: Vec<TrexDefaults> = Vec::new();
    let mut found_video: Option<ParsedMoov> = None;

    for (btype, payload) in iter_boxes(moov) {
        match &btype {
            b"mvhd" => {
                if let Some(&ver) = payload.first() {
                    let (ts, dur) = if ver == 1 {
                        (
                            be_u32(payload, 20).unwrap_or(0) as u64,
                            be_u64(payload, 24).unwrap_or(0),
                        )
                    } else {
                        (
                            be_u32(payload, 12).unwrap_or(0) as u64,
                            be_u32(payload, 16).unwrap_or(0) as u64,
                        )
                    };
                    if ts > 0 && dur > 0 {
                        mvhd_dur_secs = dur as f64 / ts as f64;
                    }
                }
            }
            b"mvex" => {
                for (ct, cp) in iter_boxes(payload) {
                    if &ct == b"trex" && cp.len() >= 24 {
                        trex_list.push(TrexDefaults {
                            track_id: be_u32(cp, 4).unwrap_or(1),
                            default_sample_duration: be_u32(cp, 12).unwrap_or(0),
                            default_sample_size: be_u32(cp, 16).unwrap_or(0),
                            default_sample_flags: be_u32(cp, 20).unwrap_or(0),
                        });
                    }
                }
            }
            b"trak" => {
                if found_video.is_none() {
                    if let Some(v) = parse_video_trak(payload) {
                        found_video = Some(v);
                    }
                }
            }
            _ => {}
        }
    }

    let mut video = found_video.ok_or_else(|| anyhow!("No H.264 (avc1) video track in MP4"))?;
    if video.duration_secs <= 0.1 && mvhd_dur_secs > 0.1 {
        video.duration_secs = mvhd_dur_secs;
    }
    if let Some(trex) = trex_list
        .iter()
        .find(|t| t.track_id == video.track_id)
        .or_else(|| trex_list.first())
    {
        video.trex = trex.clone();
    }
    Ok(video)
}

fn parse_video_trak(trak: &[u8]) -> Option<ParsedMoov> {
    let mut track_id = 1u32;
    let mut tkhd_w = 0u32;
    let mut tkhd_h = 0u32;
    let mut mdia_bytes: Option<&[u8]> = None;

    for (bt, bp) in iter_boxes(trak) {
        match &bt {
            b"tkhd" => {
                let ver = *bp.first()?;
                track_id = if ver == 1 {
                    be_u32(bp, 20).unwrap_or(1)
                } else {
                    be_u32(bp, 12).unwrap_or(1)
                };
                if bp.len() >= 8 {
                    tkhd_w = be_u32(bp, bp.len() - 8).unwrap_or(0) >> 16;
                    tkhd_h = be_u32(bp, bp.len() - 4).unwrap_or(0) >> 16;
                }
            }
            b"mdia" => mdia_bytes = Some(bp),
            _ => {}
        }
    }

    let mdia = mdia_bytes?;
    let mut timescale = 90_000u32;
    let mut mdhd_dur_secs = 0.0f64;
    let mut is_video = false;
    let mut minf_bytes: Option<&[u8]> = None;

    for (bt, bp) in iter_boxes(mdia) {
        match &bt {
            b"mdhd" => {
                let ver = *bp.first()?;
                let (ts, dur) = if ver == 1 {
                    (be_u32(bp, 20)?, be_u64(bp, 24)?)
                } else {
                    (be_u32(bp, 12)?, be_u32(bp, 16)? as u64)
                };
                if ts > 0 {
                    timescale = ts;
                    if dur > 0 {
                        mdhd_dur_secs = dur as f64 / ts as f64;
                    }
                }
            }
            b"hdlr" => {
                if bp.len() >= 12 && &bp[8..12] == b"vide" {
                    is_video = true;
                }
            }
            b"minf" => minf_bytes = Some(bp),
            _ => {}
        }
    }

    if !is_video {
        return None;
    }

    let minf = minf_bytes?;
    let stbl = iter_boxes(minf)
        .into_iter()
        .find(|(t, _)| t == b"stbl")
        .map(|(_, p)| p)?;

    let mut width = tkhd_w;
    let mut height = tkhd_h;
    let mut nal_length_size = 4usize;
    let mut sps: Vec<Vec<u8>> = Vec::new();
    let mut pps: Vec<Vec<u8>> = Vec::new();
    let mut found_avc = false;

    let mut stts: Vec<(u32, u32)> = Vec::new();
    let mut ctts: Vec<(u32, i32)> = Vec::new();
    let mut stsc: Vec<(u32, u32)> = Vec::new();
    let mut stsz: Vec<u32> = Vec::new();
    let mut chunk_offsets: Vec<u64> = Vec::new();
    let mut stss: Vec<u32> = Vec::new();

    for (bt, bp) in iter_boxes(stbl) {
        match &bt {
            b"stsd" => {
                if bp.len() > 8 {
                    for (et, ep) in iter_boxes(&bp[8..]) {
                        if &et == b"avc1" || &et == b"avc3" {
                            if ep.len() >= 78 {
                                let w = be_u16(ep, 24).unwrap_or(0) as u32;
                                let h = be_u16(ep, 26).unwrap_or(0) as u32;
                                if w > 0 && h > 0 {
                                    width = w;
                                    height = h;
                                }
                                for (ct, cp) in iter_boxes(&ep[78..]) {
                                    if &ct == b"avcC" {
                                        if let Some((nls, s, p)) = parse_avcc(cp) {
                                            nal_length_size = nls;
                                            sps = s;
                                            pps = p;
                                            found_avc = true;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            b"stts" => {
                if let Some(count) = be_u32(bp, 4) {
                    let mut p = 8;
                    for _ in 0..count {
                        if p + 8 > bp.len() {
                            break;
                        }
                        stts.push((be_u32(bp, p).unwrap_or(0), be_u32(bp, p + 4).unwrap_or(1)));
                        p += 8;
                    }
                }
            }
            b"ctts" => {
                if let Some(count) = be_u32(bp, 4) {
                    let ver = *bp.first().unwrap_or(&0);
                    let mut p = 8;
                    for _ in 0..count {
                        if p + 8 > bp.len() {
                            break;
                        }
                        let c = be_u32(bp, p).unwrap_or(0);
                        let off = if ver == 1 {
                            be_i32(bp, p + 4).unwrap_or(0)
                        } else {
                            be_u32(bp, p + 4).unwrap_or(0) as i32
                        };
                        ctts.push((c, off));
                        p += 8;
                    }
                }
            }
            b"stsc" => {
                if let Some(count) = be_u32(bp, 4) {
                    let mut p = 8;
                    for _ in 0..count {
                        if p + 12 > bp.len() {
                            break;
                        }
                        stsc.push((be_u32(bp, p).unwrap_or(1), be_u32(bp, p + 4).unwrap_or(1)));
                        p += 12;
                    }
                }
            }
            b"stsz" => {
                let def_sz = be_u32(bp, 4).unwrap_or(0);
                let count = be_u32(bp, 8).unwrap_or(0) as usize;
                if count > 0 && count <= 5_000_000 {
                    if def_sz > 0 {
                        stsz = vec![def_sz; count];
                    } else {
                        let mut p = 12;
                        stsz.reserve(count);
                        for _ in 0..count {
                            if p + 4 > bp.len() {
                                break;
                            }
                            stsz.push(be_u32(bp, p).unwrap_or(0));
                            p += 4;
                        }
                    }
                }
            }
            b"stco" => {
                if let Some(count) = be_u32(bp, 4) {
                    let mut p = 8;
                    chunk_offsets.reserve(count as usize);
                    for _ in 0..count {
                        if p + 4 > bp.len() {
                            break;
                        }
                        chunk_offsets.push(be_u32(bp, p).unwrap_or(0) as u64);
                        p += 4;
                    }
                }
            }
            b"co64" => {
                if let Some(count) = be_u32(bp, 4) {
                    let mut p = 8;
                    chunk_offsets.reserve(count as usize);
                    for _ in 0..count {
                        if p + 8 > bp.len() {
                            break;
                        }
                        chunk_offsets.push(be_u64(bp, p).unwrap_or(0));
                        p += 8;
                    }
                }
            }
            b"stss" => {
                if let Some(count) = be_u32(bp, 4) {
                    let mut p = 8;
                    stss.reserve(count as usize);
                    for _ in 0..count {
                        if p + 4 > bp.len() {
                            break;
                        }
                        stss.push(be_u32(bp, p).unwrap_or(0));
                        p += 4;
                    }
                }
            }
            _ => {}
        }
    }

    if !found_avc || width == 0 || height == 0 {
        return None;
    }

    let progressive_samples = if !stsz.is_empty() && !chunk_offsets.is_empty() {
        build_progressive_sample_table(&stts, &ctts, &stsc, &stsz, &chunk_offsets, &stss)
    } else {
        Vec::new()
    };

    Some(ParsedMoov {
        track_id,
        width,
        height,
        timescale,
        duration_secs: mdhd_dur_secs,
        nal_length_size,
        sps,
        pps,
        trex: TrexDefaults::default(),
        progressive_samples,
    })
}

fn parse_avcc(data: &[u8]) -> Option<(usize, Vec<Vec<u8>>, Vec<Vec<u8>>)> {
    if data.len() < 7 {
        return None;
    }
    let nal_len_size = ((data[4] & 0x03) + 1) as usize;
    let num_sps = (data[5] & 0x1F) as usize;
    let mut pos = 6usize;
    let mut sps = Vec::with_capacity(num_sps);

    for _ in 0..num_sps {
        let len = be_u16(data, pos)? as usize;
        pos += 2;
        if pos + len > data.len() {
            return None;
        }
        sps.push(data[pos..pos + len].to_vec());
        pos += len;
    }

    let num_pps = *data.get(pos)? as usize;
    pos += 1;
    let mut pps = Vec::with_capacity(num_pps);
    for _ in 0..num_pps {
        let len = be_u16(data, pos)? as usize;
        pos += 2;
        if pos + len > data.len() {
            return None;
        }
        pps.push(data[pos..pos + len].to_vec());
        pos += len;
    }

    Some((nal_len_size, sps, pps))
}

fn build_progressive_sample_table(
    stts: &[(u32, u32)],
    ctts: &[(u32, i32)],
    stsc: &[(u32, u32)],
    stsz: &[u32],
    chunk_offsets: &[u64],
    stss: &[u32],
) -> Vec<SampleRef> {
    let total = stsz.len();
    let mut dts_and_dur: Vec<(i64, u32)> = Vec::with_capacity(total);
    let mut cur_dts = 0i64;
    for &(cnt, delta) in stts {
        for _ in 0..cnt {
            if dts_and_dur.len() >= total {
                break;
            }
            dts_and_dur.push((cur_dts, delta));
            cur_dts += delta as i64;
        }
    }
    while dts_and_dur.len() < total {
        dts_and_dur.push((cur_dts, 1));
        cur_dts += 1;
    }

    let mut cts_offsets: Vec<i32> = Vec::with_capacity(total);
    for &(cnt, off) in ctts {
        for _ in 0..cnt {
            if cts_offsets.len() >= total {
                break;
            }
            cts_offsets.push(off);
        }
    }

    let mut sync_set = std::collections::HashSet::with_capacity(stss.len());
    for &idx1 in stss {
        if idx1 > 0 {
            sync_set.insert((idx1 - 1) as usize);
        }
    }

    let mut samples = Vec::with_capacity(total);
    let mut sample_idx = 0usize;

    for (chunk_i, &chunk_off) in chunk_offsets.iter().enumerate() {
        let chunk_num_1 = (chunk_i + 1) as u32;
        let spc = stsc
            .iter()
            .rev()
            .find(|&&(first, _)| first <= chunk_num_1)
            .map(|&(_, s)| s as usize)
            .unwrap_or(1);

        let mut off = chunk_off;
        for _ in 0..spc {
            if sample_idx >= total {
                break;
            }
            let sz = stsz[sample_idx];
            let (dts, dur) = dts_and_dur[sample_idx];
            let cts = cts_offsets.get(sample_idx).copied().unwrap_or(0) as i64;
            let is_kf = sync_set.is_empty() || sync_set.contains(&sample_idx);
            samples.push(SampleRef {
                offset: off,
                size: sz,
                pts_ticks: dts + cts,
                dur_ticks: dur,
                is_keyframe: is_kf,
            });
            off = off.saturating_add(sz as u64);
            sample_idx += 1;
        }
    }
    samples
}

fn parse_moof_samples(
    moof: &[u8],
    moof_start: u64,
    mdat_payload_offset: u64,
    target_track_id: u32,
    trex: &TrexDefaults,
    running_dts: &mut i64,
) -> Vec<SampleRef> {
    let mut out = Vec::new();

    for (bt, traf) in iter_boxes(moof) {
        if &bt != b"traf" {
            continue;
        }

        let mut track_id = target_track_id;
        let mut base_data_offset: Option<u64> = None;
        let mut def_dur = trex.default_sample_duration;
        let mut def_size = trex.default_sample_size;
        let mut def_flags = trex.default_sample_flags;
        let mut base_decode_time: Option<i64> = None;
        let mut trun_list: Vec<&[u8]> = Vec::new();

        for (ct, cp) in iter_boxes(traf) {
            match &ct {
                b"tfhd" => {
                    if cp.len() >= 8 {
                        let flags = be_u32(cp, 0).unwrap_or(0) & 0x00FF_FFFF;
                        track_id = be_u32(cp, 4).unwrap_or(target_track_id);
                        let mut p = 8usize;
                        if (flags & 0x000001) != 0 {
                            base_data_offset = be_u64(cp, p);
                            p += 8;
                        }
                        if (flags & 0x000002) != 0 {
                            p += 4;
                        }
                        if (flags & 0x000008) != 0 {
                            def_dur = be_u32(cp, p).unwrap_or(def_dur);
                            p += 4;
                        }
                        if (flags & 0x000010) != 0 {
                            def_size = be_u32(cp, p).unwrap_or(def_size);
                            p += 4;
                        }
                        if (flags & 0x000020) != 0 {
                            def_flags = be_u32(cp, p).unwrap_or(def_flags);
                        }
                    }
                }
                b"tfdt" => {
                    if let Some(&ver) = cp.first() {
                        base_decode_time = if ver == 1 {
                            be_u64(cp, 4).map(|v| v as i64)
                        } else {
                            be_u32(cp, 4).map(|v| v as i64)
                        };
                    }
                }
                b"trun" => trun_list.push(cp),
                _ => {}
            }
        }

        if track_id != target_track_id {
            continue;
        }

        let mut dts = base_decode_time.unwrap_or(*running_dts);
        let mut default_cursor = mdat_payload_offset;

        for trun in trun_list {
            if trun.len() < 8 {
                continue;
            }
            let ver = trun[0];
            let flags = be_u32(trun, 0).unwrap_or(0) & 0x00FF_FFFF;
            let sample_count = be_u32(trun, 4).unwrap_or(0) as usize;
            let mut p = 8usize;

            let mut data_cursor = if (flags & 0x000001) != 0 {
                let data_offset = be_i32(trun, p).unwrap_or(0) as i64;
                p += 4;
                let base = base_data_offset.unwrap_or(moof_start) as i64;
                base.saturating_add(data_offset).max(0) as u64
            } else {
                default_cursor
            };

            let first_sample_flags = if (flags & 0x000004) != 0 {
                let f = be_u32(trun, p);
                p += 4;
                f
            } else {
                None
            };

            out.reserve(sample_count);

            for i in 0..sample_count {
                let dur = if (flags & 0x000100) != 0 {
                    let v = be_u32(trun, p).unwrap_or(def_dur);
                    p += 4;
                    v
                } else {
                    def_dur
                };
                let size = if (flags & 0x000200) != 0 {
                    let v = be_u32(trun, p).unwrap_or(def_size);
                    p += 4;
                    v
                } else {
                    def_size
                };
                let sflags = if (flags & 0x000400) != 0 {
                    let v = be_u32(trun, p).unwrap_or(def_flags);
                    p += 4;
                    v
                } else if i == 0 {
                    first_sample_flags.unwrap_or(def_flags)
                } else {
                    def_flags
                };
                let cts = if (flags & 0x000800) != 0 {
                    let v = if ver >= 1 {
                        be_i32(trun, p).unwrap_or(0) as i64
                    } else {
                        be_u32(trun, p).unwrap_or(0) as i64
                    };
                    p += 4;
                    v
                } else {
                    0
                };

                // ISO 14496-12 sample_flags: bit 16 = sample_is_non_sync_sample (0 => keyframe),
                // and fragment sample 0 in YouTube DASH is always a sync IDR frame.
                let is_non_sync = (sflags & 0x0001_0000) != 0;
                let is_keyframe = (i == 0 && first_sample_flags.is_none() && (flags & 0x000400) == 0)
                    || !is_non_sync;

                out.push(SampleRef {
                    offset: data_cursor,
                    size,
                    pts_ticks: dts.saturating_add(cts),
                    dur_ticks: dur.max(1),
                    is_keyframe,
                });

                data_cursor = data_cursor.saturating_add(size as u64);
                dts = dts.saturating_add(dur as i64);
            }
            default_cursor = data_cursor;
        }

        *running_dts = dts;
    }

    out
}
