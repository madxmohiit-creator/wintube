use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result};
use futures_util::stream::{self, StreamExt};
use parking_lot::RwLock as SyncRwLock;
use reqwest::Client;
use serde_json::{json, Value};
use slint::{Rgba8Pixel, SharedPixelBuffer};
use tokio::sync::RwLock;

use super::models::{
    AudioTrackOption, CaptionCue, ChannelProfile, PlayerManifest, SponsorSegment, StreamFormat,
    VideoComment, VideoEngagement, VideoMetadata,
};
use super::parser::{
    collect_channel_renderers, collect_short_renderers, collect_video_renderers,
    extract_caption_tracks, extract_comments_from_next, extract_embedded_json,
    extract_json_string_field, find_channel_renderer, find_comment_count_text,
    find_comments_continuation_token, find_like_button_title, format_compact_count, format_seconds,
    normalize_https_url, parse_compact_count, parse_hls_audio_tracks, parse_relative_age_minutes,
    read_text, url_encode_query,
};
use crate::storage::db::{StoredSubscription, WatchHistoryEntry};

pub type DecodedImage = Option<SharedPixelBuffer<Rgba8Pixel>>;

const YOUTUBE_ORIGIN: &str = "https://www.youtube.com";
const YT_CONSENT_COOKIE: &str = "SOCS=CAI";
const DESKTOP_UA: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/135.0.0.0 Safari/537.36";
const IOS_UA: &str =
    "com.google.ios.youtube/20.10.4 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)";
const VISIONOS_UA: &str =
    "com.google.ios.youtube/1.02 (RealityDevice17,1; U; CPU visionOS 2_0 like Mac OS X;)";
const ANDROID_VR_UA: &str =
    "com.google.android.apps.youtube.vr.oculus/1.60.19 (Linux; U; Android 12L; eureka-user Build/SQ3A.220605.009.A1) gzip";
const ANDROID_VR_FALLBACK_UA: &str =
    "com.google.android.apps.youtube.vr.oculus/1.65.10 (Linux; U; Android 12L; eureka-user Build/SQ3A.220605.009.A1) gzip";
const ANDROID_UA: &str = "com.google.android.youtube/20.10.38 (Linux; U; Android 14) gzip";

#[derive(Debug, Clone)]
struct WebSession {
    api_key: String,
    client_version: String,
    visitor_data: String,
}

pub struct InnerTubeClient {
    http: Client,
    web_session: Arc<RwLock<Option<WebSession>>>,
    client_visitors: Arc<RwLock<HashMap<String, String>>>,
    thumb_cache_dir: PathBuf,
    thumb_mem: Arc<SyncRwLock<HashMap<String, SharedPixelBuffer<Rgba8Pixel>>>>,
    thumb_writes: Arc<AtomicU64>,
}

impl InnerTubeClient {
    pub fn new() -> Result<Self> {
        let http = Client::builder()
            .timeout(Duration::from_secs(14))
            .pool_max_idle_per_host(16)
            .tcp_nodelay(true)
            .build()?;
        let thumb_cache_dir = dirs::data_local_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("WinTube")
            .join("thumb_cache");
        let _ = std::fs::create_dir_all(&thumb_cache_dir);
        Ok(Self {
            http,
            web_session: Arc::new(RwLock::new(None)),
            client_visitors: Arc::new(RwLock::new(HashMap::new())),
            thumb_cache_dir,
            thumb_mem: Arc::new(SyncRwLock::new(HashMap::new())),
            thumb_writes: Arc::new(AtomicU64::new(0)),
        })
    }

    pub fn clear_disk_thumbnail_cache(&self) {
        self.thumb_mem.write().clear();
        if let Ok(entries) = std::fs::read_dir(&self.thumb_cache_dir) {
            for entry in entries.flatten() {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    pub fn http_client(&self) -> &Client {
        &self.http
    }

    pub async fn fetch_bytes(&self, url: &str) -> Result<Vec<u8>> {
        let res = self.http.get(url).send().await?.error_for_status()?;
        Ok(res.bytes().await?.to_vec())
    }

    async fn ensure_web_session(&self) -> Result<WebSession> {
        if let Some(existing) = self.web_session.read().await.clone() {
            return Ok(existing);
        }

        let mut visitor_data = self
            .ensure_client_visitor_data("WEB", "WEB", "2.20260301.01.00", "1", DESKTOP_UA)
            .await;

        let html = self
            .http
            .get(YOUTUBE_ORIGIN)
            .header("User-Agent", DESKTOP_UA)
            .header("Accept-Language", "en-US,en;q=0.9")
            .header("Cookie", YT_CONSENT_COOKIE)
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;

        let api_key = extract_json_string_field(&html, "INNERTUBE_API_KEY")
            .context("Could not extract YouTube public web INNERTUBE_API_KEY")?;
        let client_version = extract_json_string_field(&html, "INNERTUBE_CLIENT_VERSION")
            .unwrap_or_else(|| "2.20260301.01.00".to_string());
        if visitor_data.is_empty() {
            visitor_data = extract_json_string_field(&html, "VISITOR_DATA").unwrap_or_default();
        }

        let sess = WebSession {
            api_key,
            client_version,
            visitor_data,
        };
        *self.web_session.write().await = Some(sess.clone());
        Ok(sess)
    }

    /// Fetches & caches a client-matched visitorData token via `/youtubei/v1/visitor_id`.
    async fn ensure_client_visitor_data(
        &self,
        cache_key: &str,
        client_name: &str,
        client_version: &str,
        client_header: &str,
        ua: &str,
    ) -> String {
        if let Some(existing) = self.client_visitors.read().await.get(cache_key).cloned() {
            return existing;
        }
        let payload = json!({
            "context": {
                "client": {
                    "clientName": client_name,
                    "clientVersion": client_version,
                    "hl": "en",
                    "gl": "US"
                }
            }
        });
        let mut visitor = String::new();
        if let Ok(resp) = self
            .http
            .post(format!("{YOUTUBE_ORIGIN}/youtubei/v1/visitor_id?prettyPrint=false"))
            .header("User-Agent", ua)
            .header("X-YouTube-Client-Name", client_header)
            .header("X-YouTube-Client-Version", client_version)
            .json(&payload)
            .send()
            .await
        {
            if resp.status().is_success() {
                if let Ok(v) = resp.json::<Value>().await {
                    if let Some(vd) = v["responseContext"]["visitorData"].as_str() {
                        visitor = vd.to_string();
                    }
                }
            }
        }
        if !visitor.is_empty() {
            self.client_visitors
                .write()
                .await
                .insert(cache_key.to_string(), visitor.clone());
        }
        visitor
    }

    pub async fn ping_playback_tracking(&self, base_url: &str, user_agent: &str) {
        if !base_url.starts_with("https://") {
            return;
        }
        let cpn = format!(
            "{:016x}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(0x5275737454756265)
        );
        let sep = if base_url.contains('?') { '&' } else { '?' };
        let _ = self
            .http
            .get(format!("{base_url}{sep}cpn={cpn}&ver=2"))
            .header("User-Agent", user_agent)
            .send()
            .await;
    }

    pub async fn fetch_image(&self, url: &str) -> DecodedImage {
        if url.is_empty() {
            return None;
        }
        let normalized = normalize_https_url(url);

        // 1. Fast RAM cache lookup
        if let Some(hit) = self.thumb_mem.read().get(&normalized).cloned() {
            return Some(hit);
        }

        // 2. Persistent LRU disk cache lookup
        let cache_name = format!("{:016x}.img", fnv1a_64(normalized.as_bytes()));
        let cache_path = self.thumb_cache_dir.join(cache_name);
        let bytes = match tokio::fs::read(&cache_path).await {
            Ok(b) if !b.is_empty() => b,
            _ => {
                let fetched = self.fetch_bytes(&normalized).await.ok()?;
                if !fetched.is_empty() && fetched.len() < 4_000_000 {
                    let _ = tokio::fs::write(&cache_path, &fetched).await;
                    let writes = self.thumb_writes.fetch_add(1, Ordering::Relaxed) + 1;
                    if writes % 40 == 0 {
                        let dir = self.thumb_cache_dir.clone();
                        tokio::task::spawn_blocking(move || prune_disk_cache(&dir, 260));
                    }
                }
                fetched
            }
        };

        let decoded = image::load_from_memory(&bytes).ok()?;
        let rgba = decoded.to_rgba8();
        let (w, h) = rgba.dimensions();
        let buf = SharedPixelBuffer::clone_from_slice(rgba.as_raw(), w, h);

        let mut mem = self.thumb_mem.write();
        if mem.len() >= 140 {
            mem.clear();
        }
        mem.insert(normalized, buf.clone());
        Some(buf)
    }

    async fn fetch_images_parallel(&self, urls: Vec<String>) -> Vec<DecodedImage> {
        let futs: Vec<_> = urls
            .into_iter()
            .map(|url| async move { self.fetch_image(&url).await })
            .collect();
        stream::iter(futs).buffered(8).collect().await
    }

    pub async fn fetch_thumbnails_parallel(&self, videos: &[VideoMetadata]) -> Vec<DecodedImage> {
        self.fetch_images_parallel(videos.iter().map(|v| v.thumbnail_url.clone()).collect())
            .await
    }

    pub async fn fetch_comment_avatars_parallel(
        &self,
        comments: &[VideoComment],
    ) -> Vec<DecodedImage> {
        self.fetch_images_parallel(comments.iter().map(|c| c.avatar_url.clone()).collect())
            .await
    }

    pub async fn fetch_channel_avatars_parallel(
        &self,
        channels: &[ChannelProfile],
    ) -> Vec<DecodedImage> {
        self.fetch_images_parallel(channels.iter().map(|c| c.avatar_url.clone()).collect())
            .await
    }

    pub async fn fetch_video_engagement(&self, video_id: &str) -> Result<VideoEngagement> {
        let mut likes: u64 = 0;
        let mut dislikes: u64 = 0;
        let mut like_text = String::new();
        let mut comment_count_text = String::new();
        let mut comments: Vec<VideoComment> = Vec::new();

        // Fetch Return YouTube Dislike + watch page in parallel
        let ryd_fut = async {
            let resp = self
                .http
                .get(format!(
                    "https://returnyoutubedislikeapi.com/votes?videoId={video_id}"
                ))
                .header("User-Agent", DESKTOP_UA)
                .send()
                .await
                .ok()?;
            resp.status().is_success().then_some(resp)?.json::<Value>().await.ok()
        };
        let watch_fut = async {
            let resp = self
                .http
                .get(format!("{YOUTUBE_ORIGIN}/watch?v={video_id}"))
                .header("User-Agent", DESKTOP_UA)
                .header("Accept-Language", "en-US,en;q=0.9")
                .send()
                .await
                .ok()?;
            resp.status().is_success().then_some(resp)?.text().await.ok()
        };

        let (ryd_opt, html_opt) = tokio::join!(ryd_fut, watch_fut);

        if let Some(v) = ryd_opt {
            likes = v["likes"].as_u64().unwrap_or(0);
            dislikes = v["dislikes"].as_u64().unwrap_or(0);
        }

        if let Some(html) = html_opt {
            let api_key = extract_json_string_field(&html, "INNERTUBE_API_KEY");
            let client_ver = extract_json_string_field(&html, "INNERTUBE_CLIENT_VERSION")
                .unwrap_or_else(|| "2.20260301.01.00".to_string());

            if let Some(initial) = extract_embedded_json(&html, "var ytInitialData")
                .or_else(|| extract_embedded_json(&html, "ytInitialData"))
            {
                if let Some(lbl) = find_like_button_title(&initial) {
                    let parsed_official = parse_compact_count(&lbl);
                    if parsed_official > likes || likes < 10 {
                        like_text = lbl;
                        if parsed_official > 0 {
                            likes = parsed_official;
                        }
                    }
                }
                if let Some(count_str) = find_comment_count_text(&initial) {
                    comment_count_text = count_str;
                }
                if let (Some(key), Some(token)) =
                    (api_key, find_comments_continuation_token(&initial))
                {
                    let payload = json!({
                        "context": {
                            "client": {
                                "clientName": "WEB",
                                "clientVersion": client_ver,
                                "hl": "en",
                                "gl": "US",
                                "platform": "DESKTOP"
                            }
                        },
                        "continuation": token
                    });
                    if let Ok(c_resp) = self
                        .http
                        .post(format!(
                            "{YOUTUBE_ORIGIN}/youtubei/v1/next?key={key}&prettyPrint=false"
                        ))
                        .header("User-Agent", DESKTOP_UA)
                        .header("Origin", YOUTUBE_ORIGIN)
                        .header("Referer", format!("{YOUTUBE_ORIGIN}/watch?v={video_id}"))
                        .json(&payload)
                        .send()
                        .await
                    {
                        if c_resp.status().is_success() {
                            if let Ok(c_json) = c_resp.json::<Value>().await {
                                comments = extract_comments_from_next(&c_json, 24);
                            }
                        }
                    }
                }
            }
        }

        if like_text.is_empty() && likes > 0 {
            like_text = format_compact_count(likes);
        }
        let dislike_text = if dislikes > 0 {
            format_compact_count(dislikes)
        } else {
            "0".to_string()
        };
        let total = likes + dislikes;
        let like_ratio = if total > 0 {
            (likes as f32) / (total as f32)
        } else {
            0.92
        };

        Ok(VideoEngagement {
            likes,
            dislikes,
            like_text,
            dislike_text,
            like_ratio,
            comment_count_text,
            comments,
        })
    }

    pub async fn fetch_channel(
        &self,
        channel_query: &str,
    ) -> Result<(ChannelProfile, Vec<VideoMetadata>)> {
        let mut profile = ChannelProfile {
            name: channel_query.to_string(),
            ..Default::default()
        };

        let mut channel_id = if channel_query.starts_with("UC") && channel_query.len() == 24 {
            Some(channel_query.to_string())
        } else {
            None
        };

        if channel_id.is_none() {
            let encoded = url_encode_query(channel_query);
            let search_html = self
                .http
                .get(format!(
                    "{YOUTUBE_ORIGIN}/results?search_query={encoded}&sp=EgIQAg%3D%3D"
                ))
                .header("User-Agent", DESKTOP_UA)
                .header("Accept-Language", "en-US,en;q=0.9")
                .send()
                .await?
                .error_for_status()?
                .text()
                .await?;

            if let Some(initial) = extract_embedded_json(&search_html, "var ytInitialData")
                .or_else(|| extract_embedded_json(&search_html, "ytInitialData"))
            {
                if let Some(ch) = find_channel_renderer(&initial) {
                    if let Some(cid) = ch["channelId"].as_str() {
                        channel_id = Some(cid.to_string());
                        profile.id = cid.to_string();
                    }
                    let title = read_text(&ch["title"]);
                    if !title.is_empty() {
                        profile.name = title;
                    }
                    profile.handle = read_text(&ch["subscriberCountText"]);
                    profile.subscribers = read_text(&ch["videoCountText"]);
                    profile.description = read_text(&ch["descriptionSnippet"]);
                    if let Some(url) = ch["thumbnail"]["thumbnails"]
                        .as_array()
                        .and_then(|a| a.last())
                        .and_then(|t| t["url"].as_str())
                    {
                        profile.avatar_url = normalize_https_url(url);
                    }
                }
            }
        }

        let mut videos = Vec::new();
        let mut seen = HashSet::new();

        if let Some(cid) = channel_id {
            profile.id = cid.clone();
            if let Ok(resp) = self
                .http
                .get(format!("{YOUTUBE_ORIGIN}/channel/{cid}/videos"))
                .header("User-Agent", DESKTOP_UA)
                .header("Accept-Language", "en-US,en;q=0.9")
                .send()
                .await
            {
                if resp.status().is_success() {
                    if let Ok(ch_html) = resp.text().await {
                        if let Some(ch_data) = extract_embedded_json(&ch_html, "var ytInitialData")
                            .or_else(|| extract_embedded_json(&ch_html, "ytInitialData"))
                        {
                            if let Some(banner) = ch_data["header"]["pageHeaderRenderer"]["content"]
                                ["pageHeaderViewModel"]["banner"]["imageBannerViewModel"]["image"]
                                ["sources"]
                                .as_array()
                                .and_then(|a| a.last())
                                .and_then(|s| s["url"].as_str())
                            {
                                profile.banner_url = normalize_https_url(banner);
                            }
                            if let Some(desc) = ch_data["metadata"]["channelMetadataRenderer"]
                                ["description"]
                                .as_str()
                            {
                                if !desc.is_empty() {
                                    profile.description = desc.to_string();
                                }
                            }
                            collect_video_renderers(&ch_data, &mut videos, &mut seen, 30);
                        }
                    }
                }
            }
        }

        if videos.is_empty() {
            videos = self.search(&profile.name).await.unwrap_or_default();
        }
        for v in &mut videos {
            if v.channel.is_empty() {
                v.channel = profile.name.clone();
            }
        }

        Ok((profile, videos))
    }

    pub async fn browse_home(&self) -> Result<Vec<VideoMetadata>> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();

        if let Ok(sess) = self.ensure_web_session().await {
            for browse_id in ["FEwhat_to_watch", "FEtrending"] {
                let mut client_ctx = json!({
                    "clientName": "WEB",
                    "clientVersion": sess.client_version,
                    "hl": "en",
                    "gl": "US",
                    "platform": "DESKTOP"
                });
                if !sess.visitor_data.is_empty() {
                    client_ctx["visitorData"] = Value::String(sess.visitor_data.clone());
                }
                let payload = json!({
                    "context": { "client": client_ctx },
                    "browseId": browse_id
                });

                if let Ok(resp) = self
                    .http
                    .post(format!(
                        "{YOUTUBE_ORIGIN}/youtubei/v1/browse?key={}&prettyPrint=false",
                        sess.api_key
                    ))
                    .header("User-Agent", DESKTOP_UA)
                    .header("X-YouTube-Client-Name", "1")
                    .header("X-YouTube-Client-Version", &sess.client_version)
                    .header("Origin", YOUTUBE_ORIGIN)
                    .header("Cookie", YT_CONSENT_COOKIE)
                    .json(&payload)
                    .send()
                    .await
                {
                    if resp.status().is_success() {
                        if let Ok(json_val) = resp.json::<Value>().await {
                            collect_video_renderers(&json_val, &mut out, &mut seen, 30);
                            if out.len() >= 12 {
                                return Ok(out);
                            }
                        }
                    }
                }
            }
        }

        if out.len() < 12 {
            let (b0, b1, b2, b3) = tokio::join!(
                self.search("trending videos today"),
                self.search("technology review"),
                self.search("popular music videos"),
                self.search("gaming highlights"),
            );
            let batches = [
                b0.unwrap_or_default(),
                b1.unwrap_or_default(),
                b2.unwrap_or_default(),
                b3.unwrap_or_default(),
            ];
            for round in 0..8 {
                for batch in &batches {
                    if let Some(v) = batch.get(round) {
                        if seen.insert(v.id.clone()) {
                            out.push(v.clone());
                            if out.len() >= 28 {
                                return Ok(out);
                            }
                        }
                    }
                }
            }
        }

        Ok(out)
    }

    pub async fn fetch_related_official(&self, video_id: &str) -> Result<Vec<VideoMetadata>> {
        let mut results = Vec::new();
        let mut seen = HashSet::new();

        if let Ok(sess) = self.ensure_web_session().await {
            let payload = json!({
                "context": {
                    "client": {
                        "clientName": "WEB",
                        "clientVersion": sess.client_version,
                        "hl": "en",
                        "gl": "US",
                        "platform": "DESKTOP"
                    }
                },
                "videoId": video_id
            });
            if let Ok(resp) = self
                .http
                .post(format!(
                    "{YOUTUBE_ORIGIN}/youtubei/v1/next?key={}&prettyPrint=false",
                    sess.api_key
                ))
                .header("User-Agent", DESKTOP_UA)
                .header("X-YouTube-Client-Name", "1")
                .header("X-YouTube-Client-Version", &sess.client_version)
                .header("Origin", YOUTUBE_ORIGIN)
                .json(&payload)
                .send()
                .await
            {
                if resp.status().is_success() {
                    if let Ok(json_val) = resp.json::<Value>().await {
                        collect_video_renderers(&json_val, &mut results, &mut seen, 24);
                    }
                }
            }
        }

        if results.is_empty() {
            let html = self
                .http
                .get(format!("{YOUTUBE_ORIGIN}/watch?v={video_id}"))
                .header("User-Agent", DESKTOP_UA)
                .header("Accept-Language", "en-US,en;q=0.9")
                .send()
                .await?
                .error_for_status()?
                .text()
                .await?;
            if let Some(initial_data) = extract_embedded_json(&html, "var ytInitialData")
                .or_else(|| extract_embedded_json(&html, "ytInitialData"))
            {
                collect_video_renderers(&initial_data, &mut results, &mut seen, 24);
            }
        }

        Ok(results)
    }

    pub async fn recommend_for_user(
        &self,
        history: &[WatchHistoryEntry],
        channel_affinities: &HashMap<String, u32>,
    ) -> Result<Vec<VideoMetadata>> {
        if history.is_empty() {
            return self.browse_home().await;
        }

        let watched_ids: HashSet<String> = history.iter().map(|h| h.video_id.clone()).collect();
        let seeds: Vec<(usize, String)> = history
            .iter()
            .take(3)
            .enumerate()
            .map(|(idx, h)| (idx, h.video_id.clone()))
            .collect();

        let seed_batches: Vec<(usize, Vec<VideoMetadata>)> = stream::iter(seeds.into_iter().map(
            |(seed_idx, vid)| async move {
                let list = self.fetch_related_official(&vid).await.unwrap_or_default();
                (seed_idx, list)
            },
        ))
        .buffered(3)
        .collect()
        .await;

        let mut scored: HashMap<String, (f64, VideoMetadata)> = HashMap::new();
        for (seed_idx, list) in seed_batches {
            let recency_weight = match seed_idx {
                0 => 1.0,
                1 => 0.72,
                _ => 0.50,
            };
            for (rank, video) in list.into_iter().enumerate() {
                if watched_ids.contains(&video.id) {
                    continue;
                }
                let rank_score = (24usize.saturating_sub(rank) as f64) * recency_weight;
                let chan_boost = channel_affinities
                    .get(&video.channel.to_lowercase())
                    .copied()
                    .unwrap_or(0)
                    .min(6) as f64
                    * 3.5;

                scored
                    .entry(video.id.clone())
                    .and_modify(|(score, _)| *score += rank_score + 12.0)
                    .or_insert((rank_score + chan_boost, video));
            }
        }

        if scored.is_empty() {
            return self.browse_home().await;
        }

        let mut ranked: Vec<(f64, VideoMetadata)> = scored.into_values().collect();
        ranked.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));

        let mut final_list = Vec::with_capacity(28);
        let mut deferred = Vec::new();
        let mut channel_counts: HashMap<String, usize> = HashMap::new();

        for (_, video) in ranked {
            let count = channel_counts
                .entry(video.channel.to_lowercase())
                .or_insert(0);
            if *count < 2 {
                *count += 1;
                final_list.push(video);
            } else {
                deferred.push(video);
            }
            if final_list.len() >= 28 {
                break;
            }
        }
        for video in deferred {
            if final_list.len() >= 28 {
                break;
            }
            final_list.push(video);
        }

        Ok(final_list)
    }

    pub async fn search(&self, query: &str) -> Result<Vec<VideoMetadata>> {
        let (videos, _) = self.search_with_filter(query, "relevance").await?;
        Ok(videos)
    }

    pub async fn search_with_filter(
        &self,
        query: &str,
        filter: &str,
    ) -> Result<(Vec<VideoMetadata>, Vec<ChannelProfile>)> {
        let sp_candidates: Vec<Option<&str>> = match filter {
            "channels" => vec![Some("EgIQAg==")],
            "shorts" => vec![Some("EgIQCQ==")],
            "latest" => vec![Some("EgIIAw=="), Some("EgIIBA=="), None],
            _ => vec![None],
        };

        let mut videos = Vec::new();
        let mut channels = Vec::new();
        let mut seen_videos = HashSet::new();
        let mut seen_channels = HashSet::new();

        for sp in sp_candidates {
            let mut got_results = false;

            if let Ok(sess) = self.ensure_web_session().await {
                let mut payload = json!({
                    "context": {
                        "client": {
                            "clientName": "WEB",
                            "clientVersion": sess.client_version,
                            "hl": "en",
                            "gl": "US",
                            "platform": "DESKTOP"
                        }
                    },
                    "query": query
                });
                if let Some(params) = sp {
                    payload["params"] = Value::String(params.to_string());
                }

                if let Ok(resp) = self
                    .http
                    .post(format!(
                        "{YOUTUBE_ORIGIN}/youtubei/v1/search?key={}&prettyPrint=false",
                        sess.api_key
                    ))
                    .header("User-Agent", DESKTOP_UA)
                    .header("X-YouTube-Client-Name", "1")
                    .header("X-YouTube-Client-Version", &sess.client_version)
                    .header("Origin", YOUTUBE_ORIGIN)
                    .header("Cookie", YT_CONSENT_COOKIE)
                    .json(&payload)
                    .send()
                    .await
                {
                    if resp.status().is_success() {
                        if let Ok(data) = resp.json::<Value>().await {
                            got_results = collect_search_payload(
                                &data,
                                filter,
                                &mut videos,
                                &mut channels,
                                &mut seen_videos,
                                &mut seen_channels,
                            );
                        }
                    }
                }
            }

            if !got_results {
                let encoded = url_encode_query(query);
                let url = match sp {
                    Some(params) => format!(
                        "{YOUTUBE_ORIGIN}/results?search_query={encoded}&sp={}",
                        url_encode_query(params)
                    ),
                    None => format!("{YOUTUBE_ORIGIN}/results?search_query={encoded}"),
                };
                if let Ok(resp) = self
                    .http
                    .get(url)
                    .header("User-Agent", DESKTOP_UA)
                    .header("Accept-Language", "en-US,en;q=0.9")
                    .header("Cookie", YT_CONSENT_COOKIE)
                    .send()
                    .await
                {
                    if resp.status().is_success() {
                        if let Ok(html) = resp.text().await {
                            if let Some(data) = extract_embedded_json(&html, "var ytInitialData")
                                .or_else(|| extract_embedded_json(&html, "ytInitialData"))
                            {
                                got_results = collect_search_payload(
                                    &data,
                                    filter,
                                    &mut videos,
                                    &mut channels,
                                    &mut seen_videos,
                                    &mut seen_channels,
                                );
                            }
                        }
                    }
                }
            }

            if got_results {
                break;
            }
        }

        if filter == "latest" && videos.len() > 1 {
            videos.sort_by_key(|v| parse_relative_age_minutes(&v.published));
        }

        Ok((videos, channels))
    }

    async fn probe_stream_live(&self, url: &str, ua: &str, content_len: Option<u64>) -> bool {
        let sep = if url.contains('?') { '&' } else { '?' };
        let head_ok = self
            .http
            .get(format!("{url}{sep}range=0-65535"))
            .header("User-Agent", ua)
            .timeout(Duration::from_secs(6))
            .send()
            .await
            .map(|r| r.status().is_success() || r.status().as_u16() == 206)
            .unwrap_or(false);
        if !head_ok {
            return false;
        }
        if content_len.unwrap_or(0) > 2_500_000 {
            return self
                .http
                .get(format!("{url}{sep}range=1048576-1114111"))
                .header("User-Agent", ua)
                .timeout(Duration::from_secs(6))
                .send()
                .await
                .map(|r| r.status().is_success() || r.status().as_u16() == 206)
                .unwrap_or(false);
        }
        true
    }

    pub async fn fetch_player(&self, video_id: &str) -> Result<PlayerManifest> {
        self.fetch_player_excluding(video_id, &[]).await
    }

    pub async fn fetch_player_excluding(
        &self,
        video_id: &str,
        exclude_clients: &[String],
    ) -> Result<PlayerManifest> {
        struct Profile<'a> {
            name: &'a str,
            api_name: &'a str,
            header_id: &'a str,
            version: &'a str,
            ua: &'a str,
            client_json: Value,
        }

        let profiles = [
            Profile {
                name: "IOS",
                api_name: "IOS",
                header_id: "5",
                version: "20.10.4",
                ua: IOS_UA,
                client_json: json!({
                    "clientName": "IOS", "clientVersion": "20.10.4",
                    "deviceMake": "Apple", "deviceModel": "iPhone16,2",
                    "osName": "iPhone", "osVersion": "18.3.2.22D82",
                    "hl": "en", "gl": "US"
                }),
            },
            Profile {
                name: "ANDROID_VR",
                api_name: "ANDROID_VR",
                header_id: "28",
                version: "1.60.19",
                ua: ANDROID_VR_UA,
                client_json: json!({
                    "clientName": "ANDROID_VR", "clientVersion": "1.60.19",
                    "deviceMake": "Oculus", "deviceModel": "Quest 3",
                    "androidSdkVersion": 32, "osName": "Android", "osVersion": "12L",
                    "hl": "en", "gl": "US"
                }),
            },
            Profile {
                name: "ANDROID",
                api_name: "ANDROID",
                header_id: "3",
                version: "20.10.38",
                ua: ANDROID_UA,
                client_json: json!({
                    "clientName": "ANDROID", "clientVersion": "20.10.38",
                    "androidSdkVersion": 34, "osName": "Android", "osVersion": "14",
                    "hl": "en", "gl": "US"
                }),
            },
            Profile {
                name: "VISIONOS",
                api_name: "VISIONOS",
                header_id: "101",
                version: "1.02",
                ua: VISIONOS_UA,
                client_json: json!({
                    "clientName": "VISIONOS", "clientVersion": "1.02",
                    "deviceMake": "Apple", "deviceModel": "RealityDevice17,1",
                    "osName": "visionOS", "osVersion": "2.0",
                    "hl": "en", "gl": "US"
                }),
            },
            Profile {
                name: "ANDROID_VR_FALLBACK",
                api_name: "ANDROID_VR",
                header_id: "28",
                version: "1.65.10",
                ua: ANDROID_VR_FALLBACK_UA,
                client_json: json!({
                    "clientName": "ANDROID_VR", "clientVersion": "1.65.10",
                    "deviceMake": "Oculus", "deviceModel": "Quest 3",
                    "androidSdkVersion": 32, "osName": "Android", "osVersion": "12L",
                    "hl": "en", "gl": "US"
                }),
            },
        ];

        let mut chosen: Option<(Value, String, String, bool)> = None;
        let mut fallback: Option<(Value, String, String, bool)> = None;

        for p in &profiles {
            if exclude_clients.iter().any(|ex| ex.eq_ignore_ascii_case(p.name)) {
                continue;
            }

            let visitor = self
                .ensure_client_visitor_data(p.name, p.api_name, p.version, p.header_id, p.ua)
                .await;

            let mut client_ctx = p.client_json.clone();
            if !visitor.is_empty() {
                client_ctx["visitorData"] = Value::String(visitor.clone());
            }

            let payload = json!({
                "context": { "client": client_ctx },
                "videoId": video_id,
                "contentCheckOk": true,
                "racyCheckOk": true
            });

            let mut req = self
                .http
                .post(format!("{YOUTUBE_ORIGIN}/youtubei/v1/player?prettyPrint=false"))
                .header("X-YouTube-Client-Name", p.header_id)
                .header("X-YouTube-Client-Version", p.version)
                .header("User-Agent", p.ua)
                .json(&payload);
            if !visitor.is_empty() {
                req = req.header("X-Goog-Visitor-Id", &visitor);
            }

            let Ok(resp) = req.send().await else { continue };
            if !resp.status().is_success() {
                continue;
            }
            let Ok(json_val) = resp.json::<Value>().await else { continue };
            if json_val["playabilityStatus"]["status"].as_str() != Some("OK") {
                continue;
            }

            let prog = first_stream_candidate(&json_val["streamingData"]["formats"], true);
            let adap = first_stream_candidate(&json_val["streamingData"]["adaptiveFormats"], true);
            let aud = first_stream_candidate(&json_val["streamingData"]["adaptiveFormats"], false);

            let adap_ok = match (&adap, &aud) {
                (Some((vu, vl)), Some((au, al))) => {
                    let (v_ok, a_ok) = tokio::join!(
                        self.probe_stream_live(vu, p.ua, *vl),
                        self.probe_stream_live(au, p.ua, *al),
                    );
                    v_ok && a_ok
                }
                (Some((vu, vl)), None) => self.probe_stream_live(vu, p.ua, *vl).await,
                _ => false,
            };
            let prog_ok = match &prog {
                Some((pu, pl)) => self.probe_stream_live(pu, p.ua, *pl).await,
                None => false,
            };

            if adap_ok || prog_ok {
                chosen = Some((json_val, p.name.to_string(), p.ua.to_string(), prog_ok));
                break;
            } else if (adap.is_some()
                || prog.is_some()
                || json_val["streamingData"]["hlsManifestUrl"].as_str().is_some())
                && fallback.is_none()
            {
                fallback = Some((json_val, p.name.to_string(), p.ua.to_string(), prog.is_some()));
            }
        }

        let (response, client_used, user_agent, allow_progressive) = match chosen.or(fallback) {
            Some(c) => c,
            None => {
                let html = self
                    .http
                    .get(format!("{YOUTUBE_ORIGIN}/watch?v={video_id}"))
                    .header("User-Agent", DESKTOP_UA)
                    .header("Accept-Language", "en-US,en;q=0.9")
                    .header("Cookie", YT_CONSENT_COOKIE)
                    .send()
                    .await?
                    .error_for_status()?
                    .text()
                    .await?;
                let parsed = extract_embedded_json(&html, "var ytInitialPlayerResponse")
                    .or_else(|| extract_embedded_json(&html, "ytInitialPlayerResponse"))
                    .context("Failed to extract YouTube player payload")?;
                (parsed, "WEB_FALLBACK".to_string(), DESKTOP_UA.to_string(), true)
            }
        };

        let playability_status = response["playabilityStatus"]["status"]
            .as_str()
            .unwrap_or("UNKNOWN")
            .to_string();
        let hls_manifest_url = response["streamingData"]["hlsManifestUrl"]
            .as_str()
            .map(str::to_string);
        let playback_tracking_url = response["playbackTracking"]["videostatsPlaybackUrl"]
            ["baseUrl"]
            .as_str()
            .map(str::to_string);

        let details = &response["videoDetails"];
        let duration_secs = details["lengthSeconds"]
            .as_str()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);

        let metadata = VideoMetadata {
            id: video_id.to_string(),
            title: details["title"].as_str().unwrap_or("Untitled").to_string(),
            channel: details["author"].as_str().unwrap_or("YouTube").to_string(),
            duration: format_seconds(duration_secs),
            views: details["viewCount"].as_str().unwrap_or("").to_string(),
            published: String::new(),
            category: String::new(),
            thumbnail_url: format!("https://i.ytimg.com/vi/{video_id}/hqdefault.jpg"),
            description: details["shortDescription"].as_str().unwrap_or("").to_string(),
        };

        let mut formats = Vec::new();
        let mut audio_tracks = Vec::new();

        for (is_progressive, key) in [(true, "formats"), (false, "adaptiveFormats")] {
            if is_progressive && !allow_progressive {
                continue;
            }
            if let Some(arr) = response["streamingData"][key].as_array() {
                for f in arr {
                    let mime_raw = f["mimeType"].as_str().unwrap_or("video/mp4");
                    let mime_type = mime_raw.split(';').next().unwrap_or("video/mp4").to_string();
                    let codecs = mime_raw
                        .split("codecs=")
                        .nth(1)
                        .unwrap_or("av01")
                        .trim_matches('"')
                        .to_string();
                    let url_opt = f["url"].as_str().map(str::to_string);

                    if mime_type.starts_with("audio/mp4") {
                        if let Some(u) = &url_opt {
                            let label = f["audioTrack"]["displayName"]
                                .as_str()
                                .unwrap_or("Original Audio")
                                .to_string();
                            let lang = f["audioTrack"]["id"]
                                .as_str()
                                .unwrap_or("en")
                                .split('.')
                                .next()
                                .unwrap_or("en")
                                .to_string();
                            let is_original = label.to_lowercase().contains("original")
                                || f["audioTrack"]["audioIsDefault"].as_bool().unwrap_or(false);
                            audio_tracks.push(AudioTrackOption {
                                id: format!("itag-{}", f["itag"].as_u64().unwrap_or(0)),
                                label,
                                language: lang,
                                is_original,
                                content_length: f["contentLength"]
                                    .as_str()
                                    .and_then(|s| s.parse().ok()),
                                url: u.clone(),
                            });
                        }
                    }

                    formats.push(StreamFormat {
                        itag: f["itag"].as_u64().unwrap_or(0) as u32,
                        quality_label: f["qualityLabel"]
                            .as_str()
                            .or_else(|| f["audioQuality"].as_str())
                            .unwrap_or("Adaptive")
                            .to_string(),
                        mime_type,
                        codecs,
                        bitrate: f["bitrate"].as_u64().unwrap_or(0),
                        fps: f["fps"].as_u64().map(|v| v as u32),
                        width: f["width"].as_u64().map(|v| v as u32),
                        height: f["height"].as_u64().map(|v| v as u32),
                        content_length: f["contentLength"].as_str().and_then(|s| s.parse().ok()),
                        is_progressive,
                        url: url_opt,
                    });
                }
            }
        }

        audio_tracks.sort_by_key(|t| {
            (
                if t.is_original { 0 } else { 1 },
                if t.language.to_lowercase().starts_with("en") { 0 } else { 1 },
            )
        });

        if audio_tracks.is_empty() {
            if let Some(hls_url) = &hls_manifest_url {
                if let Ok(resp) = self
                    .http
                    .get(hls_url)
                    .header("User-Agent", &user_agent)
                    .send()
                    .await
                {
                    if let Ok(m3u8) = resp.text().await {
                        audio_tracks.extend(parse_hls_audio_tracks(&m3u8));
                    }
                }
            }
        }

        let mut seen_audio = HashSet::new();
        audio_tracks.retain(|t| {
            seen_audio.insert(format!(
                "{}::{}",
                t.language.to_lowercase(),
                t.label.to_lowercase()
            ))
        });

        let caption_tracks = extract_caption_tracks(&response);

        Ok(PlayerManifest {
            metadata,
            playability_status,
            client_used,
            user_agent,
            hls_manifest_url,
            playback_tracking_url,
            formats,
            audio_tracks,
            caption_tracks,
        })
    }

    /// Queries SponsorBlock public API for skip segments across the user's selected categories.
    pub async fn fetch_sponsorblock_segments(
        &self,
        video_id: &str,
        categories: &[&str],
    ) -> Vec<SponsorSegment> {
        if categories.is_empty() {
            return Vec::new();
        }
        let encoded_cats = categories
            .iter()
            .map(|c| format!("%22{c}%22"))
            .collect::<Vec<_>>()
            .join("%2C");
        let url = format!(
            "https://sponsor.ajay.app/api/skipSegments?videoID={video_id}&categories=%5B{encoded_cats}%5D"
        );
        let Ok(resp) = self
            .http
            .get(url)
            .header("User-Agent", DESKTOP_UA)
            .timeout(Duration::from_secs(4))
            .send()
            .await
        else {
            return Vec::new();
        };
        if !resp.status().is_success() {
            return Vec::new();
        }
        let Ok(arr) = resp.json::<Value>().await else {
            return Vec::new();
        };
        let mut out = Vec::new();
        if let Some(items) = arr.as_array() {
            for item in items {
                let category = item["category"].as_str().unwrap_or("sponsor").to_string();
                if let Some(seg) = item["segment"].as_array() {
                    if seg.len() >= 2 {
                        let start = seg[0].as_f64().unwrap_or(0.0);
                        let end = seg[1].as_f64().unwrap_or(0.0);
                        if end > start + 0.8 {
                            out.push(SponsorSegment {
                                category,
                                start_secs: start,
                                end_secs: end,
                            });
                        }
                    }
                }
            }
        }
        out.sort_by(|a, b| {
            a.start_secs
                .partial_cmp(&b.start_secs)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        out
    }

    /// Queries DeArrow crowdsourced branding API for clean, non-clickbait titles.
    pub async fn fetch_dearrow_title(&self, video_id: &str) -> Option<String> {
        if video_id.is_empty() {
            return None;
        }
        let url = format!("https://sponsor.ajay.app/api/branding?videoID={video_id}");
        let resp = self
            .http
            .get(url)
            .header("User-Agent", DESKTOP_UA)
            .timeout(Duration::from_secs(3))
            .send()
            .await
            .ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let json = resp.json::<Value>().await.ok()?;
        let titles = json["titles"].as_array()?;
        for item in titles {
            let votes = item["votes"].as_i64().unwrap_or(0);
            let locked = item["locked"].as_bool().unwrap_or(false);
            let original = item["original"].as_bool().unwrap_or(false);
            if !original && (locked || votes >= 0) {
                if let Some(raw) = item["title"].as_str() {
                    let clean = raw.replace('>', "").trim().to_string();
                    if !clean.is_empty() {
                        return Some(clean);
                    }
                }
            }
        }
        None
    }

    /// Downloads timed captions in YouTube `json3` format for native glass subtitle rendering.
    pub async fn fetch_captions(&self, base_url: &str) -> Vec<CaptionCue> {
        if base_url.is_empty() {
            return Vec::new();
        }
        let sep = if base_url.contains('?') { '&' } else { '?' };
        let url = if base_url.contains("fmt=") {
            base_url.to_string()
        } else {
            format!("{base_url}{sep}fmt=json3")
        };
        let Ok(resp) = self
            .http
            .get(&url)
            .header("User-Agent", DESKTOP_UA)
            .timeout(Duration::from_secs(6))
            .send()
            .await
        else {
            return Vec::new();
        };
        if !resp.status().is_success() {
            return Vec::new();
        }
        let Ok(json) = resp.json::<Value>().await else {
            return Vec::new();
        };
        let mut cues = Vec::new();
        if let Some(events) = json["events"].as_array() {
            for ev in events {
                let Some(start_ms) = ev["tStartMs"].as_u64() else {
                    continue;
                };
                let dur_ms = ev["dDurationMs"].as_u64().unwrap_or(3200).max(500);
                let Some(segs) = ev["segs"].as_array() else {
                    continue;
                };
                let text: String = segs
                    .iter()
                    .filter_map(|s| s["utf8"].as_str())
                    .collect::<String>()
                    .replace('\n', " ")
                    .trim()
                    .to_string();
                if !text.is_empty() {
                    cues.push(CaptionCue {
                        start_ms,
                        end_ms: start_ms.saturating_add(dur_ms),
                        text,
                    });
                }
            }
        }
        cues
    }

    /// Aggregates latest uploads across locally subscribed channels without requiring Google sign-in.
    pub async fn fetch_subscriptions_feed(
        &self,
        subs: &[StoredSubscription],
    ) -> Vec<VideoMetadata> {
        if subs.is_empty() {
            return Vec::new();
        }
        let queries: Vec<String> = subs
            .iter()
            .take(8)
            .map(|s| {
                if s.id.starts_with("UC") && s.id.len() == 24 {
                    s.id.clone()
                } else {
                    s.name.clone()
                }
            })
            .collect();

        let batches: Vec<Vec<VideoMetadata>> = stream::iter(queries.into_iter().map(|q| async move {
            self.fetch_channel(&q)
                .await
                .map(|(_, vids)| vids)
                .unwrap_or_default()
        }))
        .buffered(4)
        .collect()
        .await;

        let mut merged = Vec::new();
        let mut seen = HashSet::new();
        for round in 0..8 {
            for batch in &batches {
                if let Some(v) = batch.get(round) {
                    if seen.insert(v.id.clone()) {
                        merged.push(v.clone());
                        if merged.len() >= 32 {
                            return merged;
                        }
                    }
                }
            }
        }
        merged
    }
}

fn first_stream_candidate(arr_val: &Value, is_video: bool) -> Option<(String, Option<u64>)> {
    arr_val
        .as_array()?
        .iter()
        .find(|f| {
            let Some(mime) = f["mimeType"].as_str() else {
                return false;
            };
            f["url"].as_str().is_some()
                && if is_video {
                    mime.contains("video/mp4") && mime.contains("avc1")
                } else {
                    mime.starts_with("audio/mp4")
                }
        })
        .and_then(|f| {
            Some((
                f["url"].as_str()?.to_string(),
                f["contentLength"].as_str().and_then(|s| s.parse::<u64>().ok()),
            ))
        })
}

fn collect_search_payload(
    data: &Value,
    filter: &str,
    videos: &mut Vec<VideoMetadata>,
    channels: &mut Vec<ChannelProfile>,
    seen_videos: &mut HashSet<String>,
    seen_channels: &mut HashSet<String>,
) -> bool {
    match filter {
        "channels" => {
            collect_channel_renderers(data, channels, seen_channels, 24);
            !channels.is_empty()
        }
        "shorts" => {
            collect_short_renderers(data, videos, seen_videos, 30);
            if videos.is_empty() {
                collect_video_renderers(data, videos, seen_videos, 24);
            }
            !videos.is_empty()
        }
        _ => {
            collect_video_renderers(data, videos, seen_videos, 30);
            videos.len() >= 8
        }
    }
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn prune_disk_cache(dir: &Path, max_files: usize) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(PathBuf, SystemTime)> = entries
        .flatten()
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            if !meta.is_file() {
                return None;
            }
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            Some((e.path(), modified))
        })
        .collect();
    if files.len() <= max_files {
        return;
    }
    files.sort_by_key(|(_, t)| *t);
    let remove_count = files.len().saturating_sub(max_files);
    for (p, _) in files.into_iter().take(remove_count) {
        let _ = std::fs::remove_file(p);
    }
}
