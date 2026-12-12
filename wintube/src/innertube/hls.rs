//! 100% pure-Rust HLS (.m3u8) master & media playlist parser written from scratch.
//! Parses YouTube IOS/VISIONOS streamingData.hlsManifestUrl for:
//! - Selectable video resolutions (#EXT-X-STREAM-INF)
//! - Multi-language audio tracks (#EXT-X-MEDIA:TYPE=AUDIO) with smart Original-first ranking
//!   to defeat YouTube's regional auto-dubbing.

#![allow(dead_code)]

#[derive(Debug, Clone)]
pub struct HlsAudioTrack {
    pub group_id: String,
    pub name: String,
    pub language: String,
    pub is_default: bool,
    pub is_original: bool,
    pub uri: String,
}

#[derive(Debug, Clone)]
pub struct HlsVideoVariant {
    pub bandwidth: u64,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub codecs: String,
    pub audio_group: String,
    pub uri: String,
}

#[derive(Debug, Clone, Default)]
pub struct HlsMasterManifest {
    pub audio_tracks: Vec<HlsAudioTrack>,
    pub video_variants: Vec<HlsVideoVariant>,
}

impl HlsMasterManifest {
    pub fn parse(text: &str) -> Self {
        let mut audio_tracks = Vec::new();
        let mut video_variants = Vec::new();
        let lines: Vec<&str> = text.lines().map(str::trim).collect();

        let mut i = 0;
        while i < lines.len() {
            let line = lines[i];
            if let Some(rest) = line.strip_prefix("#EXT-X-MEDIA:") {
                let attrs = parse_attr_list(rest);
                if attrs.get("TYPE").map(String::as_str) == Some("AUDIO") {
                    if let Some(uri) = attrs.get("URI").cloned() {
                        let name = attrs.get("NAME").cloned().unwrap_or_default();
                        let language = attrs.get("LANGUAGE").cloned().unwrap_or_default();
                        let group_id = attrs.get("GROUP-ID").cloned().unwrap_or_default();
                        let is_default =
                            attrs.get("DEFAULT").map(String::as_str) == Some("YES");
                        let is_original = name.to_lowercase().contains("original");

                        audio_tracks.push(HlsAudioTrack {
                            group_id,
                            name,
                            language,
                            is_default,
                            is_original,
                            uri,
                        });
                    }
                }
            } else if let Some(rest) = line.strip_prefix("#EXT-X-STREAM-INF:") {
                let attrs = parse_attr_list(rest);
                if let Some(next_uri) = lines.get(i + 1).copied() {
                    if !next_uri.is_empty() && !next_uri.starts_with('#') {
                        let bandwidth = attrs
                            .get("BANDWIDTH")
                            .and_then(|s| s.parse::<u64>().ok())
                            .unwrap_or(0);
                        let (width, height) = attrs
                            .get("RESOLUTION")
                            .and_then(|r| {
                                let mut parts = r.split('x');
                                let w = parts.next()?.parse::<u32>().ok()?;
                                let h = parts.next()?.parse::<u32>().ok()?;
                                Some((w, h))
                            })
                            .unwrap_or((0, 0));
                        let fps = attrs
                            .get("FRAME-RATE")
                            .and_then(|s| s.parse::<f64>().ok())
                            .map(|f| f.round() as u32)
                            .unwrap_or(30);
                        let codecs = attrs.get("CODECS").cloned().unwrap_or_default();
                        let audio_group = attrs.get("AUDIO").cloned().unwrap_or_default();

                        video_variants.push(HlsVideoVariant {
                            bandwidth,
                            width,
                            height,
                            fps,
                            codecs,
                            audio_group,
                            uri: next_uri.to_string(),
                        });
                        i += 1;
                    }
                }
            }
            i += 1;
        }

        // Rank audio tracks so Original audio ALWAYS beats regional auto-dubs (e.g., bn/es/hi before en)
        audio_tracks.sort_by_key(|t| {
            let orig_rank = if t.is_original { 0 } else { 1 };
            let en_rank = if t.language.to_lowercase().starts_with("en") {
                0
            } else {
                1
            };
            let def_rank = if t.is_default { 0 } else { 1 };
            (orig_rank, en_rank, def_rank)
        });

        // Sort video variants highest resolution / H.264-preferred first
        video_variants.sort_by(|a, b| {
            b.height
                .cmp(&a.height)
                .then_with(|| {
                    let a_h264 = a.codecs.contains("avc1");
                    let b_h264 = b.codecs.contains("avc1");
                    b_h264.cmp(&a_h264)
                })
                .then_with(|| b.bandwidth.cmp(&a.bandwidth))
        });

        Self {
            audio_tracks,
            video_variants,
        }
    }

    /// Picks the best preferred audio track matching an optional audio group ID.
    /// Explicitly prioritizes tracks labeled "original", then English ("en*"), then DEFAULT=YES.
    pub fn preferred_audio(&self, preferred_group: Option<&str>) -> Option<&HlsAudioTrack> {
        if let Some(group) = preferred_group {
            if !group.is_empty() {
                if let Some(found) = self
                    .audio_tracks
                    .iter()
                    .find(|t| t.group_id == group && t.is_original)
                {
                    return Some(found);
                }
                if let Some(found) = self
                    .audio_tracks
                    .iter()
                    .find(|t| t.group_id == group && t.language.to_lowercase().starts_with("en"))
                {
                    return Some(found);
                }
                if let Some(found) = self.audio_tracks.iter().find(|t| t.group_id == group) {
                    return Some(found);
                }
            }
        }
        self.audio_tracks.first()
    }

    /// Picks the closest H.264-compatible video variant near `target_height` (e.g., 720p or 480p).
    pub fn pick_variant(&self, target_height: u32) -> Option<&HlsVideoVariant> {
        let h264: Vec<&HlsVideoVariant> = self
            .video_variants
            .iter()
            .filter(|v| v.codecs.contains("avc1"))
            .collect();
        let pool = if h264.is_empty() {
            self.video_variants.iter().collect::<Vec<_>>()
        } else {
            h264
        };
        pool.into_iter()
            .min_by_key(|v| (v.height as i32 - target_height as i32).unsigned_abs())
    }
}

/// Parses segment URIs out of an HLS media playlist (.m3u8).
pub fn parse_media_playlist_segments(text: &str) -> Vec<String> {
    let mut segments = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if let Some(rest) = line.strip_prefix("#EXT-X-MAP:") {
            let attrs = parse_attr_list(rest);
            if let Some(uri) = attrs.get("URI") {
                if uri.starts_with("https://") {
                    segments.push(uri.clone());
                }
            }
        } else if !line.is_empty() && !line.starts_with('#') && line.starts_with("https://") {
            segments.push(line.to_string());
        }
    }
    segments
}

fn parse_attr_list(input: &str) -> std::collections::HashMap<String, String> {
    let mut map = std::collections::HashMap::new();
    let bytes = input.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b',') {
            i += 1;
        }
        let key_start = i;
        while i < bytes.len() && bytes[i] != b'=' {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let key = input[key_start..i].trim().to_string();
        i += 1; // skip '='

        let val = if i < bytes.len() && bytes[i] == b'"' {
            i += 1;
            let val_start = i;
            while i < bytes.len() && bytes[i] != b'"' {
                i += 1;
            }
            let s = input[val_start..i].to_string();
            if i < bytes.len() && bytes[i] == b'"' {
                i += 1;
            }
            s
        } else {
            let val_start = i;
            while i < bytes.len() && bytes[i] != b',' {
                i += 1;
            }
            input[val_start..i].trim().to_string()
        };

        if !key.is_empty() {
            map.insert(key, val);
        }
    }

    map
}
