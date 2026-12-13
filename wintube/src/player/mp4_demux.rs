use anyhow::{anyhow, Result};

/// A single video sample located inside an MP4 container.
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct VideoSample {
    pub offset: usize,
    pub size: usize,
    pub dts_ms: u64,
    pub pts_ms: u64,
    pub duration_ms: u64,
    pub is_keyframe: bool,
}

#[derive(Debug, Clone, Copy, Default)]
struct TrexDefaults {
    track_id: u32,
    default_sample_duration: u32,
    default_sample_size: u32,
    default_sample_flags: u32,
}

/// Pure-Rust ISO-BMFF (MP4 + Fragmented fMP4) H.264/AVC video track demuxer written from scratch.
/// Supports both classic progressive MP4 (`moov` stbl) and YouTube DASH fragmented MP4 (`moof`/`mdat`).
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct Mp4VideoTrack {
    pub track_id: u32,
    pub timescale: u32,
    pub duration_secs: f64,
    pub nal_length_size: usize,
    pub sps_list: Vec<Vec<u8>>,
    pub pps_list: Vec<Vec<u8>>,
    pub samples: Vec<VideoSample>,
    pub is_fragmented: bool,
    next_fragment_pos: usize,
    frag_acc_ticks: u64,
    default_sample_duration: u32,
    default_sample_size: u32,
    default_sample_flags: u32,
}

impl Mp4VideoTrack {
    /// Parses a complete or partially downloaded MP4 byte buffer (progressive or fragmented fMP4).
    pub fn parse(data: &[u8]) -> Result<Self> {
        let mut pos = 0usize;
        let mut moov_slice: Option<&[u8]> = None;

        while pos + 8 <= data.len() {
            let Ok((box_type, header_len, box_len)) = read_box_header(data, pos) else {
                break;
            };
            if &box_type == b"moov" {
                moov_slice = Some(&data[pos + header_len..pos + box_len]);
                break;
            }
            pos += box_len;
        }

        let moov = moov_slice.ok_or_else(|| anyhow!("MP4 container missing moov box"))?;
        let movie_duration_secs = find_child_box(moov, b"mvhd")
            .and_then(parse_mvhd_duration_secs)
            .unwrap_or(0.0);
        let trex_list = find_child_box(moov, b"mvex")
            .map(parse_mvex_trex)
            .unwrap_or_default();

        let mut mpos = 0usize;
        while mpos + 8 <= moov.len() {
            let Ok((box_type, header_len, box_len)) = read_box_header(moov, mpos) else {
                break;
            };
            if &box_type == b"trak" {
                let trak = &moov[mpos + header_len..mpos + box_len];
                if let Ok(mut track) = parse_video_trak(trak, movie_duration_secs, &trex_list) {
                    if track.is_fragmented {
                        track.parse_new_fragments(data);
                    }
                    return Ok(track);
                }
            }
            mpos += box_len;
        }

        Err(anyhow!("No H.264 (avc1/avcC) video track found in MP4 stream"))
    }

    /// Incrementally scans newly downloaded bytes for complete `moof` + `mdat` fragments (fMP4).
    /// Returns the number of newly added samples.
    pub fn parse_new_fragments(&mut self, data: &[u8]) -> usize {
        if !self.is_fragmented {
            return 0;
        }
        let before = self.samples.len();
        let mut pos = self.next_fragment_pos;

        while pos + 8 <= data.len() {
            let Ok((box_type, header_len, box_len)) = read_box_header(data, pos) else {
                // Box extends past currently downloaded buffer — wait for more bytes
                break;
            };

            if &box_type == b"moof" {
                let moof_offset = pos;
                let moof_end = pos + box_len;
                // Wait until the accompanying `mdat` box is also completely buffered
                if moof_end + 8 > data.len() {
                    break;
                }
                let Ok((next_type, next_hlen, next_blen)) = read_box_header(data, moof_end) else {
                    break;
                };
                let mdat_payload_offset = if &next_type == b"mdat" {
                    Some(moof_end + next_hlen)
                } else {
                    None
                };

                let moof_body = &data[pos + header_len..moof_end];
                self.parse_moof(moof_body, moof_offset, mdat_payload_offset);

                pos = if &next_type == b"mdat" {
                    moof_end + next_blen
                } else {
                    moof_end
                };
                self.next_fragment_pos = pos;
            } else {
                pos += box_len;
                self.next_fragment_pos = pos;
            }
        }

        if let Some(last) = self.samples.last() {
            let end_secs = (last.pts_ms + last.duration_ms) as f64 / 1000.0;
            if end_secs > self.duration_secs {
                self.duration_secs = end_secs;
            }
        }

        self.samples.len().saturating_sub(before)
    }

    fn parse_moof(&mut self, moof_body: &[u8], moof_offset: usize, mdat_payload_offset: Option<usize>) {
        let mut pos = 0usize;
        while pos + 8 <= moof_body.len() {
            let Ok((bt, hlen, blen)) = read_box_header(moof_body, pos) else {
                break;
            };
            if &bt == b"traf" {
                let traf = &moof_body[pos + hlen..pos + blen];
                self.parse_traf(traf, moof_offset, mdat_payload_offset);
            }
            pos += blen;
        }
    }

    fn parse_traf(&mut self, traf: &[u8], moof_offset: usize, mdat_payload_offset: Option<usize>) {
        let Some(tfhd) = find_child_box(traf, b"tfhd") else {
            return;
        };
        if tfhd.len() < 8 {
            return;
        }
        let tf_flags = u32::from_be_bytes([0, tfhd[1], tfhd[2], tfhd[3]]);
        let traf_track_id = u32::from_be_bytes([tfhd[4], tfhd[5], tfhd[6], tfhd[7]]);
        if self.track_id != 0 && traf_track_id != self.track_id {
            return;
        }

        let mut cursor = 8usize;
        let mut base_data_offset = moof_offset as u64;
        let mut def_duration = self.default_sample_duration;
        let mut def_size = self.default_sample_size;
        let mut def_flags = self.default_sample_flags;

        if tf_flags & 0x000001 != 0 && cursor + 8 <= tfhd.len() {
            base_data_offset = u64::from_be_bytes([
                tfhd[cursor],
                tfhd[cursor + 1],
                tfhd[cursor + 2],
                tfhd[cursor + 3],
                tfhd[cursor + 4],
                tfhd[cursor + 5],
                tfhd[cursor + 6],
                tfhd[cursor + 7],
            ]);
            cursor += 8;
        }
        if tf_flags & 0x000002 != 0 && cursor + 4 <= tfhd.len() {
            cursor += 4; // sample_description_index
        }
        if tf_flags & 0x000008 != 0 && cursor + 4 <= tfhd.len() {
            def_duration = u32::from_be_bytes([
                tfhd[cursor],
                tfhd[cursor + 1],
                tfhd[cursor + 2],
                tfhd[cursor + 3],
            ]);
            cursor += 4;
        }
        if tf_flags & 0x000010 != 0 && cursor + 4 <= tfhd.len() {
            def_size = u32::from_be_bytes([
                tfhd[cursor],
                tfhd[cursor + 1],
                tfhd[cursor + 2],
                tfhd[cursor + 3],
            ]);
            cursor += 4;
        }
        if tf_flags & 0x000020 != 0 && cursor + 4 <= tfhd.len() {
            def_flags = u32::from_be_bytes([
                tfhd[cursor],
                tfhd[cursor + 1],
                tfhd[cursor + 2],
                tfhd[cursor + 3],
            ]);
        }

        if let Some(tfdt) = find_child_box(traf, b"tfdt") {
            if tfdt.len() >= 8 {
                let ver = tfdt[0];
                if ver == 1 && tfdt.len() >= 12 {
                    self.frag_acc_ticks = u64::from_be_bytes([
                        tfdt[4], tfdt[5], tfdt[6], tfdt[7], tfdt[8], tfdt[9], tfdt[10], tfdt[11],
                    ]);
                } else {
                    self.frag_acc_ticks =
                        u32::from_be_bytes([tfdt[4], tfdt[5], tfdt[6], tfdt[7]]) as u64;
                }
            }
        }

        // Iterate over all `trun` boxes in `traf`
        let mut tpos = 0usize;
        while tpos + 8 <= traf.len() {
            let Ok((bt, hlen, blen)) = read_box_header(traf, tpos) else {
                break;
            };
            if &bt == b"trun" {
                let trun = &traf[tpos + hlen..tpos + blen];
                self.parse_trun(
                    trun,
                    base_data_offset,
                    mdat_payload_offset,
                    def_duration,
                    def_size,
                    def_flags,
                );
            }
            tpos += blen;
        }
    }

    fn parse_trun(
        &mut self,
        trun: &[u8],
        base_data_offset: u64,
        mdat_payload_offset: Option<usize>,
        def_duration: u32,
        def_size: u32,
        def_flags: u32,
    ) {
        if trun.len() < 8 {
            return;
        }
        let version = trun[0];
        let flags = u32::from_be_bytes([0, trun[1], trun[2], trun[3]]);
        let sample_count = u32::from_be_bytes([trun[4], trun[5], trun[6], trun[7]]) as usize;
        let mut cursor = 8usize;

        let mut running_offset = if flags & 0x000001 != 0 && cursor + 4 <= trun.len() {
            let data_offset = i32::from_be_bytes([
                trun[cursor],
                trun[cursor + 1],
                trun[cursor + 2],
                trun[cursor + 3],
            ]) as i64;
            cursor += 4;
            (base_data_offset as i64 + data_offset).max(0) as usize
        } else {
            mdat_payload_offset.unwrap_or(base_data_offset as usize)
        };

        let first_sample_flags = if flags & 0x000004 != 0 && cursor + 4 <= trun.len() {
            let v = u32::from_be_bytes([
                trun[cursor],
                trun[cursor + 1],
                trun[cursor + 2],
                trun[cursor + 3],
            ]);
            cursor += 4;
            Some(v)
        } else {
            None
        };

        let ts = self.timescale.max(1) as u64;
        for i in 0..sample_count {
            let dur = if flags & 0x000100 != 0 {
                if cursor + 4 > trun.len() {
                    break;
                }
                let v = u32::from_be_bytes([
                    trun[cursor],
                    trun[cursor + 1],
                    trun[cursor + 2],
                    trun[cursor + 3],
                ]);
                cursor += 4;
                v
            } else {
                def_duration.max(1)
            };

            let size = if flags & 0x000200 != 0 {
                if cursor + 4 > trun.len() {
                    break;
                }
                let v = u32::from_be_bytes([
                    trun[cursor],
                    trun[cursor + 1],
                    trun[cursor + 2],
                    trun[cursor + 3],
                ]) as usize;
                cursor += 4;
                v
            } else {
                def_size as usize
            };

            let sflags = if flags & 0x000400 != 0 {
                if cursor + 4 > trun.len() {
                    break;
                }
                let v = u32::from_be_bytes([
                    trun[cursor],
                    trun[cursor + 1],
                    trun[cursor + 2],
                    trun[cursor + 3],
                ]);
                cursor += 4;
                v
            } else if i == 0 {
                first_sample_flags.unwrap_or(def_flags)
            } else {
                def_flags
            };

            let cto_ticks: i64 = if flags & 0x000800 != 0 {
                if cursor + 4 > trun.len() {
                    break;
                }
                let raw = [
                    trun[cursor],
                    trun[cursor + 1],
                    trun[cursor + 2],
                    trun[cursor + 3],
                ];
                cursor += 4;
                if version == 0 {
                    u32::from_be_bytes(raw) as i64
                } else {
                    i32::from_be_bytes(raw) as i64
                }
            } else {
                0
            };

            let dts_ms = (self.frag_acc_ticks * 1000) / ts;
            let pts_ticks = (self.frag_acc_ticks as i64 + cto_ticks).max(0) as u64;
            let pts_ms = (pts_ticks * 1000) / ts;
            let duration_ms = ((dur as u64 * 1000) / ts).max(16);
            // ISO 14496-12 sample_is_non_sync_sample is bit 16 (0x00010000)
            let is_keyframe = (sflags & 0x0001_0000) == 0 && (i == 0 || (sflags & 0x0200_0000) != 0);

            if size > 0 {
                self.samples.push(VideoSample {
                    offset: running_offset,
                    size,
                    dts_ms,
                    pts_ms,
                    duration_ms,
                    is_keyframe,
                });
            }
            running_offset = running_offset.saturating_add(size);
            self.frag_acc_ticks = self.frag_acc_ticks.saturating_add(dur as u64);
        }
    }

    /// Converts sample `index` from AVCC length-prefixed NALs into an Annex-B H.264 access unit.
    /// Prepends SPS/PPS parameter sets on keyframes (or when `force_headers` is true).
    #[allow(dead_code)]
    pub fn extract_annex_b_sample(&self, data: &[u8], index: usize, force_headers: bool) -> Option<Vec<u8>> {
        let sample = self.samples.get(index)?;
        let end = sample.offset.checked_add(sample.size)?;
        if end > data.len() {
            return None;
        }
        self.extract_annex_b_from_raw(&data[sample.offset..end], sample.is_keyframe || force_headers)
    }

    /// Converts an already-sliced raw AVCC sample buffer into an Annex-B H.264 access unit.
    pub fn extract_annex_b_from_raw(&self, raw: &[u8], include_headers: bool) -> Option<Vec<u8>> {
        let mut out = Vec::with_capacity(raw.len() + 128);

        if include_headers {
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

fn parse_mvhd_duration_secs(mvhd: &[u8]) -> Option<f64> {
    if mvhd.len() < 20 {
        return None;
    }
    let version = mvhd[0];
    if version == 1 {
        if mvhd.len() < 32 {
            return None;
        }
        let ts = u32::from_be_bytes([mvhd[20], mvhd[21], mvhd[22], mvhd[23]]).max(1) as f64;
        let dur = u64::from_be_bytes([
            mvhd[24], mvhd[25], mvhd[26], mvhd[27], mvhd[28], mvhd[29], mvhd[30], mvhd[31],
        ]) as f64;
        Some(dur / ts)
    } else {
        let ts = u32::from_be_bytes([mvhd[12], mvhd[13], mvhd[14], mvhd[15]]).max(1) as f64;
        let dur = u32::from_be_bytes([mvhd[16], mvhd[17], mvhd[18], mvhd[19]]) as f64;
        Some(dur / ts)
    }
}

fn parse_mvex_trex(mvex: &[u8]) -> Vec<TrexDefaults> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos + 8 <= mvex.len() {
        let Ok((bt, hlen, blen)) = read_box_header(mvex, pos) else {
            break;
        };
        if &bt == b"trex" {
            let body = &mvex[pos + hlen..pos + blen];
            if body.len() >= 24 {
                out.push(TrexDefaults {
                    track_id: u32::from_be_bytes([body[4], body[5], body[6], body[7]]),
                    default_sample_duration: u32::from_be_bytes([
                        body[12], body[13], body[14], body[15],
                    ]),
                    default_sample_size: u32::from_be_bytes([
                        body[16], body[17], body[18], body[19],
                    ]),
                    default_sample_flags: u32::from_be_bytes([
                        body[20], body[21], body[22], body[23],
                    ]),
                });
            }
        }
        pos += blen;
    }
    out
}

fn parse_tkhd_track_id(tkhd: &[u8]) -> u32 {
    if tkhd.len() < 16 {
        return 0;
    }
    if tkhd[0] == 1 && tkhd.len() >= 24 {
        u32::from_be_bytes([tkhd[20], tkhd[21], tkhd[22], tkhd[23]])
    } else {
        u32::from_be_bytes([tkhd[12], tkhd[13], tkhd[14], tkhd[15]])
    }
}

fn parse_video_trak(
    trak: &[u8],
    movie_duration_secs: f64,
    trex_list: &[TrexDefaults],
) -> Result<Mp4VideoTrack> {
    let track_id = find_child_box(trak, b"tkhd")
        .map(parse_tkhd_track_id)
        .unwrap_or(0);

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

    let sample_sizes = find_child_box(stbl, b"stsz")
        .and_then(|b| parse_stsz(b).ok())
        .unwrap_or_default();

    let trex = trex_list
        .iter()
        .find(|t| t.track_id == track_id)
        .copied()
        .unwrap_or_default();

    // Fragmented MP4 (YouTube DASH adaptiveFormats): stsz is empty, samples live in `moof` + `mdat`
    if sample_sizes.is_empty() {
        return Ok(Mp4VideoTrack {
            track_id,
            timescale,
            duration_secs: movie_duration_secs.max(1.0),
            nal_length_size,
            sps_list,
            pps_list,
            samples: Vec::new(),
            is_fragmented: true,
            next_fragment_pos: 0,
            frag_acc_ticks: 0,
            default_sample_duration: trex.default_sample_duration,
            default_sample_size: trex.default_sample_size,
            default_sample_flags: trex.default_sample_flags,
        });
    }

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

    let ctts_offsets = find_child_box(stbl, b"ctts")
        .and_then(|b| parse_ctts(b, sample_sizes.len()).ok())
        .unwrap_or_default();

    let sample_offsets = compute_sample_offsets(&sample_sizes, &stsc_entries, &chunk_offsets)?;
    let mut samples = Vec::with_capacity(sample_sizes.len());
    let mut acc_ticks: u64 = 0;

    for (idx, (&size, &offset)) in sample_sizes.iter().zip(sample_offsets.iter()).enumerate() {
        let delta = *sample_deltas.get(idx).unwrap_or(&1) as u64;
        let dts_ms = (acc_ticks * 1000) / (timescale.max(1) as u64);
        let ctts = *ctts_offsets.get(idx).unwrap_or(&0) as i64;
        let pts_ticks = (acc_ticks as i64 + ctts).max(0) as u64;
        let pts_ms = (pts_ticks * 1000) / (timescale.max(1) as u64);
        let duration_ms = ((delta * 1000) / (timescale.max(1) as u64)).max(16);
        let sample_num = (idx + 1) as u32;
        let is_keyframe = keyframes.is_empty() || keyframes.binary_search(&sample_num).is_ok();

        samples.push(VideoSample {
            offset,
            size,
            dts_ms,
            pts_ms,
            duration_ms,
            is_keyframe,
        });
        acc_ticks += delta;
    }

    let duration_secs = (acc_ticks as f64 / timescale.max(1) as f64).max(movie_duration_secs);
    Ok(Mp4VideoTrack {
        track_id,
        timescale,
        duration_secs,
        nal_length_size,
        sps_list,
        pps_list,
        samples,
        is_fragmented: false,
        next_fragment_pos: 0,
        frag_acc_ticks: 0,
        default_sample_duration: trex.default_sample_duration,
        default_sample_size: trex.default_sample_size,
        default_sample_flags: trex.default_sample_flags,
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

fn parse_ctts(ctts: &[u8], expected: usize) -> Result<Vec<i32>> {
    if ctts.len() < 8 {
        return Err(anyhow!("Truncated ctts"));
    }
    let version = ctts[0];
    let entry_count = u32::from_be_bytes([ctts[4], ctts[5], ctts[6], ctts[7]]) as usize;
    let mut offsets = Vec::with_capacity(expected);
    let mut pos = 8usize;
    for _ in 0..entry_count {
        if pos + 8 > ctts.len() {
            break;
        }
        let sample_count = u32::from_be_bytes([ctts[pos], ctts[pos + 1], ctts[pos + 2], ctts[pos + 3]]);
        let raw_offset = u32::from_be_bytes([ctts[pos + 4], ctts[pos + 5], ctts[pos + 6], ctts[pos + 7]]);
        let signed_offset = if version == 1 {
            raw_offset as i32
        } else {
            (raw_offset as i64).min(i32::MAX as i64) as i32
        };
        pos += 8;
        for _ in 0..sample_count {
            offsets.push(signed_offset);
            if offsets.len() >= expected {
                return Ok(offsets);
            }
        }
    }
    Ok(offsets)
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
