use std::collections::HashSet;

use serde_json::Value;

use super::models::{AudioTrackOption, ChannelProfile, VideoComment, VideoMetadata};

pub fn normalize_https_url(url: &str) -> String {
    if url.starts_with("//") {
        format!("https:{url}")
    } else {
        url.to_string()
    }
}

pub fn url_encode_query(input: &str) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(input.len() * 3);
    for b in input.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            _ => {
                let _ = write!(&mut out, "%{b:02X}");
            }
        }
    }
    out
}

pub fn extract_json_string_field(html: &str, field: &str) -> Option<String> {
    let needle = format!("\"{field}\":\"");
    let start = html.find(&needle)? + needle.len();
    let rest = &html[start..];
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

pub fn extract_embedded_json(html: &str, marker: &str) -> Option<Value> {
    let idx = html.find(marker)?;
    let after = &html[idx + marker.len()..];
    let rel_start = after.find('{')?;
    let slice = &after[rel_start..];

    let mut depth: i32 = 0;
    let mut in_string = false;
    let mut escaped = false;

    for (i, ch) in slice.char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
        } else {
            match ch {
                '"' => in_string = true,
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        return serde_json::from_str::<Value>(&slice[..=i]).ok();
                    }
                }
                _ => {}
            }
        }
    }
    None
}

pub fn read_text(val: &Value) -> String {
    if let Some(s) = val["simpleText"].as_str() {
        return s.to_string();
    }
    if let Some(runs) = val["runs"].as_array() {
        return runs
            .iter()
            .filter_map(|r| r["text"].as_str())
            .collect::<String>();
    }
    String::new()
}

pub fn format_seconds(total: u64) -> String {
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

pub fn format_compact_count(n: u64) -> String {
    if n >= 1_000_000_000 {
        format!("{:.1}B", (n as f64) / 1_000_000_000.0)
    } else if n >= 1_000_000 {
        format!("{:.1}M", (n as f64) / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}K", (n as f64) / 1_000.0)
    } else {
        n.to_string()
    }
}

pub fn parse_compact_count(label: &str) -> u64 {
    let cleaned = label.trim().replace(',', "").to_uppercase();
    if cleaned.is_empty() {
        return 0;
    }
    let (num_part, mult) = if let Some(s) = cleaned.strip_suffix('B') {
        (s, 1_000_000_000.0)
    } else if let Some(s) = cleaned.strip_suffix('M') {
        (s, 1_000_000.0)
    } else if let Some(s) = cleaned.strip_suffix('K') {
        (s, 1_000.0)
    } else {
        (cleaned.as_str(), 1.0)
    };
    num_part
        .trim()
        .parse::<f64>()
        .map(|v| (v * mult).max(0.0) as u64)
        .unwrap_or(0)
}

pub fn parse_relative_age_minutes(published: &str) -> u64 {
    let lower = published.to_lowercase();
    let Some(num) = lower
        .split_whitespace()
        .find_map(|tok| tok.parse::<u64>().ok())
    else {
        return u64::MAX / 2;
    };
    if lower.contains("second") {
        0
    } else if lower.contains("minute") {
        num
    } else if lower.contains("hour") {
        num.saturating_mul(60)
    } else if lower.contains("day") {
        num.saturating_mul(60 * 24)
    } else if lower.contains("week") {
        num.saturating_mul(60 * 24 * 7)
    } else if lower.contains("month") {
        num.saturating_mul(60 * 24 * 30)
    } else if lower.contains("year") {
        num.saturating_mul(60 * 24 * 365)
    } else {
        u64::MAX / 2
    }
}

pub fn collect_video_renderers(
    node: &Value,
    out: &mut Vec<VideoMetadata>,
    seen: &mut HashSet<String>,
    limit: usize,
) {
    if out.len() >= limit {
        return;
    }
    match node {
        Value::Array(arr) => {
            for item in arr {
                collect_video_renderers(item, out, seen, limit);
                if out.len() >= limit {
                    break;
                }
            }
        }
        Value::Object(map) => {
            for key in ["videoRenderer", "richItemRenderer", "compactVideoRenderer"] {
                if let Some(candidate) = map.get(key) {
                    let vr = if key == "richItemRenderer" {
                        &candidate["content"]["videoRenderer"]
                    } else {
                        candidate
                    };
                    if let Some(id) = vr["videoId"].as_str() {
                        if id.len() == 11 && seen.insert(id.to_string()) {
                            let thumb = vr["thumbnail"]["thumbnails"]
                                .as_array()
                                .and_then(|a| a.last())
                                .and_then(|t| t["url"].as_str())
                                .map(normalize_https_url)
                                .unwrap_or_else(|| {
                                    format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg")
                                });

                            let owner = read_text(&vr["ownerText"]);
                            let channel = if owner.is_empty() {
                                read_text(&vr["longBylineText"])
                            } else {
                                owner
                            };

                            out.push(VideoMetadata {
                                id: id.to_string(),
                                title: read_text(&vr["title"]),
                                channel,
                                duration: read_text(&vr["lengthText"]),
                                views: read_text(&vr["shortViewCountText"]),
                                published: read_text(&vr["publishedTimeText"]),
                                category: String::new(),
                                thumbnail_url: thumb,
                                description: String::new(),
                            });
                        }
                    }
                }
            }

            if let Some(lvm) = map.get("lockupViewModel") {
                let content_type = lvm["contentType"].as_str().unwrap_or("");
                if content_type.is_empty() || content_type == "LOCKUP_CONTENT_TYPE_VIDEO" {
                    if let Some(id) = lvm["contentId"].as_str() {
                        if id.len() == 11 && seen.insert(id.to_string()) {
                            let meta = &lvm["metadata"]["lockupMetadataViewModel"];
                            let title = meta["title"]["content"].as_str().unwrap_or("").to_string();
                            if !title.is_empty() {
                                let rows =
                                    &meta["metadata"]["contentMetadataViewModel"]["metadataRows"];
                                let channel = rows[0]["metadataParts"][0]["text"]["content"]
                                    .as_str()
                                    .unwrap_or("")
                                    .to_string();
                                let views = rows[1]["metadataParts"][0]["text"]["content"]
                                    .as_str()
                                    .unwrap_or("")
                                    .to_string();
                                let published = rows[1]["metadataParts"][1]["text"]["content"]
                                    .as_str()
                                    .unwrap_or("")
                                    .to_string();
                                let thumb = lvm["contentImage"]["thumbnailViewModel"]["image"]
                                    ["sources"]
                                    .as_array()
                                    .and_then(|a| a.last())
                                    .and_then(|s| s["url"].as_str())
                                    .map(normalize_https_url)
                                    .unwrap_or_else(|| {
                                        format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg")
                                    });
                                let duration = lvm["contentImage"]["thumbnailViewModel"]
                                    ["overlays"]
                                    .as_array()
                                    .and_then(|ovs| {
                                        ovs.iter().find_map(|ov| {
                                            ov["thumbnailBottomOverlayViewModel"]["badges"][0]
                                                ["thumbnailBadgeViewModel"]["text"]
                                                .as_str()
                                                .map(str::to_string)
                                        })
                                    })
                                    .unwrap_or_default();

                                out.push(VideoMetadata {
                                    id: id.to_string(),
                                    title,
                                    channel,
                                    duration,
                                    views,
                                    published,
                                    category: String::new(),
                                    thumbnail_url: thumb,
                                    description: String::new(),
                                });
                            }
                        }
                    }
                }
            }

            for value in map.values() {
                collect_video_renderers(value, out, seen, limit);
                if out.len() >= limit {
                    break;
                }
            }
        }
        _ => {}
    }
}

pub fn collect_short_renderers(
    node: &Value,
    out: &mut Vec<VideoMetadata>,
    seen: &mut HashSet<String>,
    limit: usize,
) {
    if out.len() >= limit {
        return;
    }
    match node {
        Value::Array(arr) => {
            for item in arr {
                collect_short_renderers(item, out, seen, limit);
                if out.len() >= limit {
                    break;
                }
            }
        }
        Value::Object(map) => {
            if let Some(s) = map.get("shortsLockupViewModel") {
                let id = s["onTap"]["innertubeCommand"]["reelWatchEndpoint"]["videoId"]
                    .as_str()
                    .unwrap_or("");
                if id.len() == 11 && seen.insert(id.to_string()) {
                    let title = s["overlayMetadata"]["primaryText"]["content"]
                        .as_str()
                        .unwrap_or("YouTube Short")
                        .to_string();
                    let views = s["overlayMetadata"]["secondaryText"]["content"]
                        .as_str()
                        .or_else(|| {
                            s["overlayMetadata"]["secondRow"]["metadataParts"][0]["text"]
                                ["content"]
                                .as_str()
                        })
                        .unwrap_or("")
                        .to_string();
                    let thumb = s["thumbnailViewModel"]["thumbnailViewModel"]["image"]["sources"]
                        .as_array()
                        .and_then(|a| a.last())
                        .and_then(|src| src["url"].as_str())
                        .map(normalize_https_url)
                        .unwrap_or_else(|| format!("https://i.ytimg.com/vi/{id}/oar2.jpg"));

                    out.push(VideoMetadata {
                        id: id.to_string(),
                        title,
                        channel: "YouTube Shorts".to_string(),
                        duration: "Short".to_string(),
                        views,
                        published: "Short".to_string(),
                        category: "Shorts".to_string(),
                        thumbnail_url: thumb,
                        description: String::new(),
                    });
                }
            }
            if let Some(r) = map.get("reelItemRenderer") {
                if let Some(id) = r["videoId"].as_str() {
                    if id.len() == 11 && seen.insert(id.to_string()) {
                        let title = read_text(&r["headline"]);
                        let views = read_text(&r["viewCountText"]);
                        let thumb = r["thumbnail"]["thumbnails"]
                            .as_array()
                            .and_then(|a| a.last())
                            .and_then(|t| t["url"].as_str())
                            .map(normalize_https_url)
                            .unwrap_or_else(|| format!("https://i.ytimg.com/vi/{id}/oar2.jpg"));

                        out.push(VideoMetadata {
                            id: id.to_string(),
                            title: if title.is_empty() {
                                "YouTube Short".to_string()
                            } else {
                                title
                            },
                            channel: "YouTube Shorts".to_string(),
                            duration: "Short".to_string(),
                            views,
                            published: "Short".to_string(),
                            category: "Shorts".to_string(),
                            thumbnail_url: thumb,
                            description: String::new(),
                        });
                    }
                }
            }
            for v in map.values() {
                collect_short_renderers(v, out, seen, limit);
                if out.len() >= limit {
                    break;
                }
            }
        }
        _ => {}
    }
}

pub fn collect_channel_renderers(
    node: &Value,
    out: &mut Vec<ChannelProfile>,
    seen: &mut HashSet<String>,
    limit: usize,
) {
    if out.len() >= limit {
        return;
    }
    match node {
        Value::Array(arr) => {
            for item in arr {
                collect_channel_renderers(item, out, seen, limit);
                if out.len() >= limit {
                    break;
                }
            }
        }
        Value::Object(map) => {
            if let Some(ch) = map.get("channelRenderer") {
                if let Some(id) = ch["channelId"].as_str() {
                    if !id.is_empty() && seen.insert(id.to_string()) {
                        let name = read_text(&ch["title"]);
                        let sub_raw = read_text(&ch["subscriberCountText"]);
                        let vid_raw = read_text(&ch["videoCountText"]);
                        let (handle, subscribers) = if sub_raw.starts_with('@') {
                            (sub_raw, vid_raw)
                        } else {
                            (
                                String::new(),
                                if !sub_raw.is_empty() {
                                    sub_raw
                                } else {
                                    vid_raw
                                },
                            )
                        };
                        let description = read_text(&ch["descriptionSnippet"]);
                        let avatar_url = ch["thumbnail"]["thumbnails"]
                            .as_array()
                            .and_then(|a| a.last())
                            .and_then(|t| t["url"].as_str())
                            .map(normalize_https_url)
                            .unwrap_or_default();

                        if !name.is_empty() {
                            out.push(ChannelProfile {
                                id: id.to_string(),
                                name,
                                handle,
                                subscribers,
                                description,
                                avatar_url,
                                banner_url: String::new(),
                            });
                        }
                    }
                }
            }
            for v in map.values() {
                collect_channel_renderers(v, out, seen, limit);
                if out.len() >= limit {
                    break;
                }
            }
        }
        _ => {}
    }
}

pub fn find_channel_renderer(node: &Value) -> Option<&Value> {
    match node {
        Value::Object(map) => {
            if let Some(ch) = map.get("channelRenderer") {
                return Some(ch);
            }
            map.values().find_map(find_channel_renderer)
        }
        Value::Array(arr) => arr.iter().find_map(find_channel_renderer),
        _ => None,
    }
}

pub fn find_like_button_title(node: &Value) -> Option<String> {
    match node {
        Value::Object(map) => {
            if let Some(seg) = map.get("segmentedLikeDislikeButtonViewModel") {
                if let Some(title) = seg["likeButtonViewModel"]["likeButtonViewModel"]
                    ["toggleButtonViewModel"]["toggleButtonViewModel"]["defaultButtonViewModel"]
                    ["buttonViewModel"]["title"]
                    .as_str()
                {
                    if !title.is_empty() {
                        return Some(title.to_string());
                    }
                }
            }
            map.values().find_map(find_like_button_title)
        }
        Value::Array(arr) => arr.iter().find_map(find_like_button_title),
        _ => None,
    }
}

pub fn find_comment_count_text(node: &Value) -> Option<String> {
    match node {
        Value::Object(map) => {
            if let Some(hdr) = map.get("commentsEntryPointHeaderRenderer") {
                let c = read_text(&hdr["commentCount"]);
                if !c.is_empty() {
                    return Some(c);
                }
            }
            map.values().find_map(find_comment_count_text)
        }
        Value::Array(arr) => arr.iter().find_map(find_comment_count_text),
        _ => None,
    }
}

pub fn find_comments_continuation_token(node: &Value) -> Option<String> {
    match node {
        Value::Object(map) => {
            let is_comments = map.get("targetId").and_then(|v| v.as_str())
                == Some("comments-section")
                || map.get("sectionIdentifier").and_then(|v| v.as_str())
                    == Some("comment-item-section");
            if is_comments {
                return find_first_token(node);
            }
            map.values().find_map(find_comments_continuation_token)
        }
        Value::Array(arr) => arr.iter().find_map(find_comments_continuation_token),
        _ => None,
    }
}

fn find_first_token(node: &Value) -> Option<String> {
    match node {
        Value::Object(map) => {
            if let Some(tok) = map
                .get("continuationCommand")
                .and_then(|c| c["token"].as_str())
            {
                if !tok.is_empty() {
                    return Some(tok.to_string());
                }
            }
            map.values().find_map(find_first_token)
        }
        Value::Array(arr) => arr.iter().find_map(find_first_token),
        _ => None,
    }
}

pub fn extract_comments_from_next(root: &Value, limit: usize) -> Vec<VideoComment> {
    let mut out = Vec::new();
    let Some(mutations) = root["frameworkUpdates"]["entityBatchUpdate"]["mutations"].as_array()
    else {
        return out;
    };
    for m in mutations {
        if out.len() >= limit {
            break;
        }
        let payload = &m["payload"]["commentEntityPayload"];
        if !payload.is_object() {
            continue;
        }
        let text = payload["properties"]["content"]["content"]
            .as_str()
            .unwrap_or("")
            .trim()
            .to_string();
        if text.is_empty() {
            continue;
        }
        out.push(VideoComment {
            id: payload["properties"]["commentId"]
                .as_str()
                .unwrap_or("")
                .to_string(),
            author: payload["author"]["displayName"]
                .as_str()
                .unwrap_or("YouTube User")
                .to_string(),
            text,
            published: payload["properties"]["publishedTime"]
                .as_str()
                .unwrap_or("")
                .to_string(),
            likes: payload["toolbar"]["likeCountNotliked"]
                .as_str()
                .unwrap_or("")
                .trim()
                .to_string(),
            avatar_url: payload["author"]["avatarThumbnailUrl"]
                .as_str()
                .map(normalize_https_url)
                .unwrap_or_default(),
        });
    }
    out
}

/// Lightweight HLS `#EXT-X-MEDIA:TYPE=AUDIO` extractor (fallback when adaptive audio tracks are empty).
pub fn parse_hls_audio_tracks(m3u8: &str) -> Vec<AudioTrackOption> {
    let mut out = Vec::new();
    for line in m3u8.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with("#EXT-X-MEDIA:") || !trimmed.contains("TYPE=AUDIO") {
            continue;
        }
        let uri = extract_m3u8_attr(trimmed, "URI");
        if uri.is_empty() {
            continue;
        }
        let name = extract_m3u8_attr(trimmed, "NAME");
        let lang = extract_m3u8_attr(trimmed, "LANGUAGE");
        let group = extract_m3u8_attr(trimmed, "GROUP-ID");
        let is_original = name.to_lowercase().contains("original")
            || trimmed.contains("DEFAULT=YES");
        out.push(AudioTrackOption {
            id: if group.is_empty() { "hls".to_string() } else { group },
            label: if name.is_empty() { lang.clone() } else { name },
            language: if lang.is_empty() { "en".to_string() } else { lang },
            is_original,
            content_length: None,
            url: uri,
        });
    }
    out
}

fn extract_m3u8_attr(line: &str, key: &str) -> String {
    let needle = format!("{key}=\"");
    let Some(start) = line.find(&needle).map(|i| i + needle.len()) else {
        return String::new();
    };
    let rest = &line[start..];
    rest.find('"').map(|e| rest[..e].to_string()).unwrap_or_default()
}

pub fn parse_duration_to_secs(text: &str) -> u64 {
    let parts: Vec<u64> = text
        .trim()
        .split(':')
        .filter_map(|p| p.trim().parse::<u64>().ok())
        .collect();
    match parts.as_slice() {
        [m, s] => m.saturating_mul(60).saturating_add(*s),
        [h, m, s] => h
            .saturating_mul(3600)
            .saturating_add(m.saturating_mul(60))
            .saturating_add(*s),
        _ => 0,
    }
}

/// Parses clickable chapters / timestamps from a YouTube video description (`0:00 Intro`, `02:15 - Topic`, etc.).
pub fn parse_description_chapters(
    description: &str,
    total_secs: u64,
) -> Vec<super::models::VideoChapter> {
    let mut out = Vec::new();
    let mut seen_secs = HashSet::new();

    for raw_line in description.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let mut found: Option<(u64, String, String)> = None;
        for token in line.split_whitespace() {
            let cleaned = token.trim_matches(|c: char| {
                matches!(c, '(' | ')' | '[' | ']' | '-' | '–' | '—' | '|' | ',' | '.')
            });
            if !cleaned.contains(':') {
                continue;
            }
            let pieces: Vec<&str> = cleaned.split(':').collect();
            if pieces.len() != 2 && pieces.len() != 3 {
                continue;
            }
            if !pieces.iter().all(|p| !p.is_empty() && p.len() <= 2 && p.bytes().all(|b| b.is_ascii_digit())) {
                continue;
            }
            let secs = parse_duration_to_secs(cleaned);
            if total_secs > 10 && secs >= total_secs {
                continue;
            }
            let title_part = line
                .replacen(token, "", 1)
                .trim()
                .trim_start_matches(|c: char| matches!(c, '-' | '–' | '—' | ':' | '|' | '•' | ' '))
                .trim()
                .to_string();
            let title = if title_part.is_empty() {
                format!("Jump to {}", format_seconds(secs))
            } else {
                title_part.chars().take(64).collect()
            };
            found = Some((secs, format_seconds(secs), title));
            break;
        }

        if let Some((secs, time_text, title)) = found {
            if seen_secs.insert(secs) {
                out.push(super::models::VideoChapter {
                    title,
                    start_secs: secs,
                    time_text,
                });
            }
        }
    }

    out.sort_by_key(|c| c.start_secs);
    out.truncate(32);
    out
}

pub fn extract_caption_tracks(response: &Value) -> Vec<super::models::CaptionTrack> {
    let mut out = Vec::new();
    let Some(arr) = response["captions"]["playerCaptionsTracklistRenderer"]["captionTracks"]
        .as_array()
    else {
        return out;
    };
    for tr in arr {
        let Some(base_url) = tr["baseUrl"].as_str() else {
            continue;
        };
        if base_url.is_empty() {
            continue;
        }
        let lang = tr["languageCode"].as_str().unwrap_or("en").to_string();
        let label = {
            let n = read_text(&tr["name"]);
            if n.is_empty() {
                lang.clone()
            } else {
                n
            }
        };
        out.push(super::models::CaptionTrack {
            label,
            language: lang,
            base_url: normalize_https_url(base_url),
        });
    }
    // Prefer English non-ASR first
    out.sort_by_key(|t| {
        let is_en = t.language.to_lowercase().starts_with("en");
        let is_auto = t.label.to_lowercase().contains("auto");
        (if is_en { 0 } else { 1 }, if is_auto { 1 } else { 0 })
    });
    out
}

