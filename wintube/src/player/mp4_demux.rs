use anyhow::{anyhow, Result};

/// A single video sample located inside an MP4 container.
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct VideoSample {
    pub offset: usize,
    pub size: usize,
    pub pts_ms: u64,
    pub duration_ms: u64,
    pub is_keyframe: bool,
}

/// Pure-Rust ISO-BMFF (MP4) H.264/AVC video track demuxer written from scratch.
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct Mp4VideoTrack {
    pub timescale: u32,
    pub duration_secs: f64,
    pub nal_length_size: usize,
    pub sps_list: Vec<Vec<u8>>,
    pub pps_list: Vec<Vec<u8>>,
    pub samples: Vec<VideoSample>,
}

impl Mp4VideoTrack {
    /// Parses an MP4 byte buffer and extracts the H.264 video track sample table + AVCC headers.
    pub fn parse(data: &[u8]) -> Result<Self> {
        let mut pos = 0usize;
        let mut moov_slice: Option<&[u8]> = None;

        while pos + 8 <= data.len() {
            let (box_type, header_len, box_len) = read_box_header(data, pos)?;
            if &box_type == b"moov" {
                moov_slice = Some(&data[pos + header_len..pos + box_len]);
                break;
            }
            pos += box_len;
        }

        let moov = moov_slice.ok_or_else(|| anyhow!("MP4 container missing moov box"))?;
        let mut mpos = 0usize;

        while mpos + 8 <= moov.len() {
            let (box_type, header_len, box_len) = read_box_header(moov, mpos)?;
            if &box_type == b"trak" {
                let trak = &moov[mpos + header_len..mpos + box_len];
                if let Ok(track) = parse_video_trak(trak) {
                    return Ok(track);
                }
            }
            mpos += box_len;
        }

        Err(anyhow!("No H.264 (avc1/avcC) video track found in MP4 stream"))
    }

    /// Converts sample `index` from AVCC length-prefixed NALs into an Annex-B H.264 access unit.
    /// Prepends SPS/PPS parameter sets on keyframes (or when `force_headers` is true).
    pub fn extract_annex_b_sample(&self, data: &[u8], index: usize, force_headers: bool) -> Option<Vec<u8>> {
        let sample = self.samples.get(index)?;
        let end = sample.offset.checked_add(sample.size)?;
        if end > data.len() {
            return None;
        }
        let raw = &data[sample.offset..end];
        let mut out = Vec::with_capacity(sample.size + 128);

        if sample.is_keyframe || force_headers {
            for sps in &self.sps_list {
                out.extend_from_slice(&[0, 0, 0, 1]);
                out.extend_from_slice(sps);
            }
            for pps in &self.pps_list {
                out.extend_from_slice(&[0, 0, 0, 1]);
                out.extend_from_slice(pps);
            }
        }

        let nls = self.nal_length_size.clamp(1, 4);
        let mut cursor = 0usize;
        while cursor + nls <= raw.len() {
            let mut nal_len = 0usize;
            for b in &raw[cursor..cursor + nls] {
                nal_len = (nal_len << 8) | (*b as usize);
            }
            cursor += nls;
            if nal_len == 0 || cursor + nal_len > raw.len() {
                break;
            }
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(&raw[cursor..cursor + nal_len]);
            cursor += nal_len;
        }

        if out.is_empty() {
            None
        } else {
            Some(out)
        }
    }

    /// Finds the nearest keyframe index at or before `target_ms` for clean seeking.
    pub fn find_keyframe_index_for_ms(&self, target_ms: u64) -> usize {
        let mut best_keyframe = 0usize;
        for (idx, s) in self.samples.iter().enumerate() {
            if s.pts_ms > target_ms {
                break;
            }
            if s.is_keyframe {
                best_keyframe = idx;
            }
        }
        best_keyframe
    }
}

fn read_box_header(buf: &[u8], offset: usize) -> Result<([u8; 4], usize, usize)> {
    if offset + 8 > buf.len() {
        return Err(anyhow!("Truncated MP4 box header"));
    }
    let size32 = u32::from_be_bytes([
        buf[offset],
        buf[offset + 1],
        buf[offset + 2],
        buf[offset + 3],
    ]) as usize;
    let box_type = [
        buf[offset + 4],
        buf[offset + 5],
        buf[offset + 6],
        buf[offset + 7],
    ];

    let (header_len, total_len) = if size32 == 1 {
        if offset + 16 > buf.len() {
            return Err(anyhow!("Truncated 64-bit MP4 box header"));
        }
        let size64 = u64::from_be_bytes([
            buf[offset + 8],
            buf[offset + 9],
            buf[offset + 10],
            buf[offset + 11],
            buf[offset + 12],
            buf[offset + 13],
            buf[offset + 14],
            buf[offset + 15],
        ]) as usize;
        (16usize, size64)
    } else if size32 == 0 {
        (8usize, buf.len() - offset)
    } else {
        (8usize, size32)
    };

    if total_len < header_len || offset + total_len > buf.len() {
        return Err(anyhow!("Invalid MP4 box bounds"));
    }

    Ok((box_type, header_len, total_len))
}

fn find_child_box<'a>(parent: &'a [u8], target: &[u8; 4]) -> Option<&'a [u8]> {
    let mut pos = 0usize;
    while pos + 8 <= parent.len() {
        let Ok((bt, hlen, blen)) = read_box_header(parent, pos) else {
            break;
        };
        if &bt == target {
            return Some(&parent[pos + hlen..pos + blen]);
        }
        pos += blen;
    }
    None
}

fn parse_video_trak(trak: &[u8]) -> Result<Mp4VideoTrack> {
    let mdia = find_child_box(trak, b"mdia").ok_or_else(|| anyhow!("Missing mdia"))?;
    let hdlr = find_child_box(mdia, b"hdlr").ok_or_else(|| anyhow!("Missing hdlr"))?;
    if hdlr.len() < 12 || &hdlr[8..12] != b"vide" {
        return Err(anyhow!("Not a video track"));
    }

    let mdhd = find_child_box(mdia, b"mdhd").ok_or_else(|| anyhow!("Missing mdhd"))?;
    let timescale = parse_mdhd_timescale(mdhd)?;

    let minf = find_child_box(mdia, b"minf").ok_or_else(|| anyhow!("Missing minf"))?;
    let stbl = find_child_box(minf, b"stbl").ok_or_else(|| anyhow!("Missing stbl"))?;

    let stsd = find_child_box(stbl, b"stsd").ok_or_else(|| anyhow!("Missing stsd"))?;
    let (nal_length_size, sps_list, pps_list) = parse_stsd_avcc(stsd)?;

    let stsz = find_child_box(stbl, b"stsz").ok_or_else(|| anyhow!("Missing stsz"))?;
    let sample_sizes = parse_stsz(stsz)?;

    let stts = find_child_box(stbl, b"stts").ok_or_else(|| anyhow!("Missing stts"))?;
    let sample_deltas = parse_stts(stts, sample_sizes.len())?;

    let stsc = find_child_box(stbl, b"stsc").ok_or_else(|| anyhow!("Missing stsc"))?;
    let stsc_entries = parse_stsc(stsc)?;

    let chunk_offsets = if let Some(stco) = find_child_box(stbl, b"stco") {
        parse_stco(stco)?
    } else if let Some(co64) = find_child_box(stbl, b"co64") {
        parse_co64(co64)?
    } else {
        return Err(anyhow!("Missing stco/co64"));
    };

    let keyframes = find_child_box(stbl, b"stss")
        .map(parse_stss)
        .unwrap_or_default();

    let sample_offsets = compute_sample_offsets(&sample_sizes, &stsc_entries, &chunk_offsets)?;
    let mut samples = Vec::with_capacity(sample_sizes.len());
    let mut acc_ticks: u64 = 0;

    for (idx, (&size, &offset)) in sample_sizes.iter().zip(sample_offsets.iter()).enumerate() {
        let delta = *sample_deltas.get(idx).unwrap_or(&1) as u64;
        let pts_ms = (acc_ticks * 1000) / (timescale.max(1) as u64);
        let duration_ms = ((delta * 1000) / (timescale.max(1) as u64)).max(16);
        let sample_num = (idx + 1) as u32;
        let is_keyframe = keyframes.is_empty() || keyframes.binary_search(&sample_num).is_ok();

        samples.push(VideoSample {
            offset,
            size,
            pts_ms,
            duration_ms,
            is_keyframe,
        });
        acc_ticks += delta;
    }

    let duration_secs = acc_ticks as f64 / timescale.max(1) as f64;
    Ok(Mp4VideoTrack {
        timescale,
        duration_secs,
        nal_length_size,
        sps_list,
        pps_list,
        samples,
    })
}

fn parse_mdhd_timescale(mdhd: &[u8]) -> Result<u32> {
    if mdhd.len() < 20 {
        return Err(anyhow!("Truncated mdhd"));
    }
    let version = mdhd[0];
    let ts = if version == 1 {
        if mdhd.len() < 28 {
            return Err(anyhow!("Truncated v1 mdhd"));
        }
        u32::from_be_bytes([mdhd[20], mdhd[21], mdhd[22], mdhd[23]])
    } else {
        u32::from_be_bytes([mdhd[12], mdhd[13], mdhd[14], mdhd[15]])
    };
    Ok(ts.max(1))
}

fn parse_stsd_avcc(stsd: &[u8]) -> Result<(usize, Vec<Vec<u8>>, Vec<Vec<u8>>)> {
    if stsd.len() < 16 {
        return Err(anyhow!("Truncated stsd"));
    }
    let mut pos = 8usize;
    while pos + 8 <= stsd.len() {
        let (entry_type, hlen, blen) = read_box_header(stsd, pos)?;
        if &entry_type == b"avc1" || &entry_type == b"avc3" {
            let entry_body = &stsd[pos + hlen..pos + blen];
            // VisualSampleEntry fixed header is 78 bytes before child boxes
            if entry_body.len() > 78 {
                if let Some(avcc) = find_child_box(&entry_body[78..], b"avcC") {
                    return parse_avcc(avcc);
                }
            }
        }
        pos += blen;
    }
    Err(anyhow!("No avcC box found in stsd"))
}

fn parse_avcc(avcc: &[u8]) -> Result<(usize, Vec<Vec<u8>>, Vec<Vec<u8>>)> {
    if avcc.len() < 7 {
        return Err(anyhow!("Truncated avcC"));
    }
    let nal_length_size = ((avcc[4] & 0x03) + 1) as usize;
    let num_sps = (avcc[5] & 0x1F) as usize;
    let mut cursor = 6usize;
    let mut sps_list = Vec::with_capacity(num_sps);

    for _ in 0..num_sps {
        if cursor + 2 > avcc.len() {
            break;
        }
        let len = u16::from_be_bytes([avcc[cursor], avcc[cursor + 1]]) as usize;
        cursor += 2;
        if cursor + len > avcc.len() {
            break;
        }
        sps_list.push(avcc[cursor..cursor + len].to_vec());
        cursor += len;
    }

    let mut pps_list = Vec::new();
    if cursor < avcc.len() {
        let num_pps = avcc[cursor] as usize;
        cursor += 1;
        for _ in 0..num_pps {
            if cursor + 2 > avcc.len() {
                break;
            }
            let len = u16::from_be_bytes([avcc[cursor], avcc[cursor + 1]]) as usize;
            cursor += 2;
            if cursor + len > avcc.len() {
                break;
            }
            pps_list.push(avcc[cursor..cursor + len].to_vec());
            cursor += len;
        }
    }

    Ok((nal_length_size, sps_list, pps_list))
}

fn parse_stsz(stsz: &[u8]) -> Result<Vec<usize>> {
    if stsz.len() < 12 {
        return Err(anyhow!("Truncated stsz"));
    }
    let uniform_size = u32::from_be_bytes([stsz[4], stsz[5], stsz[6], stsz[7]]) as usize;
    let count = u32::from_be_bytes([stsz[8], stsz[9], stsz[10], stsz[11]]) as usize;
    if uniform_size > 0 {
        return Ok(vec![uniform_size; count]);
    }
    let mut sizes = Vec::with_capacity(count);
    let mut pos = 12usize;
    for _ in 0..count {
        if pos + 4 > stsz.len() {
            break;
        }
        let s = u32::from_be_bytes([stsz[pos], stsz[pos + 1], stsz[pos + 2], stsz[pos + 3]]) as usize;
        sizes.push(s);
        pos += 4;
    }
    Ok(sizes)
}

fn parse_stts(stts: &[u8], expected: usize) -> Result<Vec<u32>> {
    if stts.len() < 8 {
        return Err(anyhow!("Truncated stts"));
    }
    let entry_count = u32::from_be_bytes([stts[4], stts[5], stts[6], stts[7]]) as usize;
    let mut deltas = Vec::with_capacity(expected);
    let mut pos = 8usize;
    for _ in 0..entry_count {
        if pos + 8 > stts.len() {
            break;
        }
        let sample_count = u32::from_be_bytes([stts[pos], stts[pos + 1], stts[pos + 2], stts[pos + 3]]);
        let sample_delta = u32::from_be_bytes([stts[pos + 4], stts[pos + 5], stts[pos + 6], stts[pos + 7]]);
        pos += 8;
        for _ in 0..sample_count {
            deltas.push(sample_delta);
            if deltas.len() >= expected {
                return Ok(deltas);
            }
        }
    }
    Ok(deltas)
}

fn parse_stsc(stsc: &[u8]) -> Result<Vec<(u32, u32)>> {
    if stsc.len() < 8 {
        return Err(anyhow!("Truncated stsc"));
    }
    let count = u32::from_be_bytes([stsc[4], stsc[5], stsc[6], stsc[7]]) as usize;
    let mut entries = Vec::with_capacity(count);
    let mut pos = 8usize;
    for _ in 0..count {
        if pos + 12 > stsc.len() {
            break;
        }
        let first_chunk = u32::from_be_bytes([stsc[pos], stsc[pos + 1], stsc[pos + 2], stsc[pos + 3]]);
        let samples_per_chunk = u32::from_be_bytes([stsc[pos + 4], stsc[pos + 5], stsc[pos + 6], stsc[pos + 7]]);
        entries.push((first_chunk, samples_per_chunk));
        pos += 12;
    }
    Ok(entries)
}

fn parse_stco(stco: &[u8]) -> Result<Vec<usize>> {
    if stco.len() < 8 {
        return Err(anyhow!("Truncated stco"));
    }
    let count = u32::from_be_bytes([stco[4], stco[5], stco[6], stco[7]]) as usize;
    let mut offsets = Vec::with_capacity(count);
    let mut pos = 8usize;
    for _ in 0..count {
        if pos + 4 > stco.len() {
            break;
        }
        let off = u32::from_be_bytes([stco[pos], stco[pos + 1], stco[pos + 2], stco[pos + 3]]) as usize;
        offsets.push(off);
        pos += 4;
    }
    Ok(offsets)
}

fn parse_co64(co64: &[u8]) -> Result<Vec<usize>> {
    if co64.len() < 8 {
        return Err(anyhow!("Truncated co64"));
    }
    let count = u32::from_be_bytes([co64[4], co64[5], co64[6], co64[7]]) as usize;
    let mut offsets = Vec::with_capacity(count);
    let mut pos = 8usize;
    for _ in 0..count {
        if pos + 8 > co64.len() {
            break;
        }
        let off = u64::from_be_bytes([
            co64[pos],
            co64[pos + 1],
            co64[pos + 2],
            co64[pos + 3],
            co64[pos + 4],
            co64[pos + 5],
            co64[pos + 6],
            co64[pos + 7],
        ]) as usize;
        offsets.push(off);
        pos += 8;
    }
    Ok(offsets)
}

fn parse_stss(stss: &[u8]) -> Vec<u32> {
    if stss.len() < 8 {
        return Vec::new();
    }
    let count = u32::from_be_bytes([stss[4], stss[5], stss[6], stss[7]]) as usize;
    let mut list = Vec::with_capacity(count);
    let mut pos = 8usize;
    for _ in 0..count {
        if pos + 4 > stss.len() {
            break;
        }
        list.push(u32::from_be_bytes([
            stss[pos],
            stss[pos + 1],
            stss[pos + 2],
            stss[pos + 3],
        ]));
        pos += 4;
    }
    list
}

fn compute_sample_offsets(
    sample_sizes: &[usize],
    stsc: &[(u32, u32)],
    chunk_offsets: &[usize],
) -> Result<Vec<usize>> {
    let mut out = Vec::with_capacity(sample_sizes.len());
    let mut sample_idx = 0usize;

    for (chunk_zero_idx, &chunk_base) in chunk_offsets.iter().enumerate() {
        let chunk_num = (chunk_zero_idx + 1) as u32;
        let mut samples_in_chunk = 1u32;
        for &(first_chunk, spc) in stsc {
            if first_chunk <= chunk_num {
                samples_in_chunk = spc;
            } else {
                break;
            }
        }

        let mut running = chunk_base;
        for _ in 0..samples_in_chunk {
            if sample_idx >= sample_sizes.len() {
                break;
            }
            out.push(running);
            running += sample_sizes[sample_idx];
            sample_idx += 1;
        }
    }

    Ok(out)
}
