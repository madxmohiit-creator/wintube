use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use futures_util::stream::{self, StreamExt};
use reqwest::Client;
use serde_json::{json, Value};
use slint::{Rgba8Pixel, SharedPixelBuffer};
use tokio::sync::RwLock;

pub type DecodedImage = Option<SharedPixelBuffer<Rgba8Pixel>>;

use super::hls::HlsMasterManifest;
use super::models::{
    AudioTrackOption, ChannelProfile, PlayerManifest, StreamFormat, VideoComment, VideoEngagement,
    VideoMetadata,
};
use crate::storage::db::WatchHistoryEntry;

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
const ANDROID_UA: &str =
    "com.google.android.youtube/20.10.38 (Linux; U; Android 14) gzip";

#[derive(Debug, Clone)]
struct InnerTubeSession {
    api_key: String,
    client_version: String,
    visitor_data: String,
}

pub struct InnerTubeClient {
    http: Client,
    session: Arc<RwLock<Option<InnerTubeSession>>>,
    client_visitors: Arc<RwLock<HashMap<String, String>>>,
}

impl InnerTubeClient {
    pub fn new() -> Result<Self> {
        let http = Client::builder()
            .timeout(Duration::from_secs(14))
            .pool_max_idle_per_host(16)
            .tcp_nodelay(true)
            .build()?;
        Ok(Self {
            http,
            session: Arc::new(RwLock::new(None)),
            client_visitors: Arc::new(RwLock::new(HashMap::new())),
        })
    }

    pub fn http_client(&self) -> &Client {
        &self.http
    }

    pub async fn fetch_bytes(&self, url: &str) -> Result<Vec<u8>> {
        let res = self.http.get(url).send().await?.error_for_status()?;
        Ok(res.bytes().await?.to_vec())
    }

    /// Dynamically bootstraps YouTube's public web InnerTube key, version & visitorData session identity.
    async fn ensure_session(&self) -> Result<InnerTubeSession> {
        if let Some(existing) = self.session.read().await.clone() {
            return Ok(existing);
        }

        // 1. Cold-bootstrap persistent visitorData via /youtubei/v1/visitor_id
        let mut visitor_data = String::new();
        let vid_payload = json!({
            "context": {
                "client": {
                    "clientName": "WEB",
                    "clientVersion": "2.20260301.01.00",
                    "hl": "en",
                    "gl": "US"
                }
            }
        });
        if let Ok(resp) = self
            .http
            .post(format!("{YOUTUBE_ORIGIN}/youtubei/v1/visitor_id?prettyPrint=false"))
            .header("User-Agent", DESKTOP_UA)
            .header("Origin", YOUTUBE_ORIGIN)
            .json(&vid_payload)
            .send()
            .await
        {
            if resp.status().is_success() {
                if let Ok(v) = resp.json::<Value>().await {
                    if let Some(vd) = v["responseContext"]["visitorData"].as_str() {
                        visitor_data = vd.to_string();
                    }
                }
            }
        }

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

        let sess = InnerTubeSession {
            api_key,
            client_version,
            visitor_data,
        };
        *self.session.write().await = Some(sess.clone());
        Ok(sess)
    }

    /// Fires YouTube's videostats playback telemetry URL so session personalization tracks playback.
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
        let url = format!("{base_url}{sep}cpn={cpn}&ver=2");
        let _ = self
            .http
            .get(&url)
            .header("User-Agent", user_agent)
            .send()
            .await;
    }

    /// Fetches & decodes a single remote image into a thread-safe RGBA pixel buffer in pure Rust.
    pub async fn fetch_image(&self, url: &str) -> DecodedImage {
        if url.is_empty() {
            return None;
        }
        let normalized = if url.starts_with("//") {
            format!("https:{url}")
        } else {
            url.to_string()
        };
        if let Ok(bytes) = self.fetch_bytes(&normalized).await {
            if let Ok(decoded) = image::load_from_memory(&bytes) {
                let rgba = decoded.to_rgba8();
                let (w, h) = rgba.dimensions();
                return Some(SharedPixelBuffer::clone_from_slice(rgba.as_raw(), w, h));
            }
        }
        None
    }

    async fn fetch_images_parallel(&self, urls: Vec<String>) -> Vec<DecodedImage> {
        let mut futs = Vec::with_capacity(urls.len());
        for url in urls {
            futs.push(async move { self.fetch_image(&url).await });
        }
        stream::iter(futs).buffered(8).collect().await
    }

    /// Parallel concurrent thumbnail fetching & RGBA decoding for raw Rust performance.
    pub async fn fetch_thumbnails_parallel(&self, videos: &[VideoMetadata]) -> Vec<DecodedImage> {
        let urls: Vec<String> = videos.iter().map(|v| v.thumbnail_url.clone()).collect();
        self.fetch_images_parallel(urls).await
    }

    pub async fn fetch_comment_avatars_parallel(
        &self,
        comments: &[VideoComment],
    ) -> Vec<DecodedImage> {
        let urls: Vec<String> = comments.iter().map(|c| c.avatar_url.clone()).collect();
        self.fetch_images_parallel(urls).await
    }

    pub async fn fetch_channel_avatars_parallel(
        &self,
        channels: &[ChannelProfile],
    ) -> Vec<DecodedImage> {
        let urls: Vec<String> = channels.iter().map(|c| c.avatar_url.clone()).collect();
        self.fetch_images_parallel(urls).await
    }

    /// Fetches real likes, dislikes (via Return YouTube Dislike + YouTube watch payload)
    /// and real top comments directly via YouTube's /youtubei/v1/next continuation token.
    pub async fn fetch_video_engagement(&self, video_id: &str) -> Result<VideoEngagement> {
        let mut likes: u64 = 0;
        let mut dislikes: u64 = 0;
        let mut like_text = String::new();
        let mut comment_count_text = String::new();
        let mut comments: Vec<VideoComment> = Vec::new();

        // 1. Return YouTube Dislike public API for accurate likes + dislikes counts
        if let Ok(resp) = self
            .http
            .get(format!(
                "https://returnyoutubedislikeapi.com/votes?videoId={video_id}"
            ))
            .header("User-Agent", DESKTOP_UA)
            .send()
            .await
        {
            if resp.status().is_success() {
                if let Ok(v) = resp.json::<Value>().await {
                    likes = v["likes"].as_u64().unwrap_or(0);
                    dislikes = v["dislikes"].as_u64().unwrap_or(0);
                }
            }
        }

        // 2. YouTube watch page for official like fallback + comments continuation token
        if let Ok(resp) = self
            .http
            .get(format!("{YOUTUBE_ORIGIN}/watch?v={video_id}"))
            .header("User-Agent", DESKTOP_UA)
            .header("Accept-Language", "en-US,en;q=0.9")
            .send()
            .await
        {
            if resp.status().is_success() {
                if let Ok(html) = resp.text().await {
                    let api_key = extract_json_string_field(&html, "INNERTUBE_API_KEY");
                    let client_ver = extract_json_string_field(&html, "INNERTUBE_CLIENT_VERSION")
                        .unwrap_or_else(|| "2.20250520.01.00".to_string());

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

    /// Resolves a YouTube channel directly in pure Rust (zero external browser)
    /// returning channel profile metadata + latest uploaded videos.
    pub async fn fetch_channel(&self, channel_query: &str) -> Result<(ChannelProfile, Vec<VideoMetadata>)> {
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

    /// Queries YouTube public web /youtubei/v1/browse directly (FEwhat_to_watch -> FEtrending -> search).
    pub async fn browse_home(&self) -> Result<Vec<VideoMetadata>> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();

        if let Ok(sess) = self.ensure_session().await {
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

            // Round-robin interleave across topics so the Home feed feels diverse and lively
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

    /// Queries YouTube's official /youtubei/v1/next related-video recommendation graph
    /// with automatic public watch page ytInitialData fallback.
    pub async fn fetch_related_official(&self, video_id: &str) -> Result<Vec<VideoMetadata>> {
        let mut results = Vec::new();
        let mut seen = HashSet::new();

        if let Ok(sess) = self.ensure_session().await {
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

    /// Personalized recommendation algorithm combining YouTube's official related-video graph
    /// across recently watched videos with local channel affinity & creator diversity ranking.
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
                    .and_modify(|(score, _)| {
                        // Co-occurrence bonus when YouTube recommends the same video across multiple watched seeds
                        *score += rank_score + 12.0;
                    })
                    .or_insert((rank_score + chan_boost, video));
            }
        }

        if scored.is_empty() {
            return self.browse_home().await;
        }

        let mut ranked: Vec<(f64, VideoMetadata)> = scored.into_values().collect();
        ranked.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));

        // Interleave creators so no single channel dominates the top grid
        let mut final_list = Vec::with_capacity(28);
        let mut deferred = Vec::new();
        let mut channel_counts: HashMap<String, usize> = HashMap::new();

        for (_, video) in ranked {
            let key = video.channel.to_lowercase();
            let count = channel_counts.entry(key).or_insert(0);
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

    /// Queries YouTube public web /youtubei/v1/search directly with ytInitialData fallback.
    pub async fn search(&self, query: &str) -> Result<Vec<VideoMetadata>> {
        let (videos, _) = self.search_with_filter(query, "relevance").await?;
        Ok(videos)
    }

    /// Queries YouTube public web search with official filter params:
    /// - "relevance": Most Relevant (default)
    /// - "latest": Latest First (This Week `EgIIAw==` -> This Month `EgIIBA==` + newest-first sort)
    /// - "channels": Channels only (`EgIQAg==`)
    /// - "shorts": YouTube Shorts only (`EgIQCQ==`)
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

            if let Ok(sess) = self.ensure_session().await {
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
                            match filter {
                                "channels" => {
                                    collect_channel_renderers(&data, &mut channels, &mut seen_channels, 24);
                                    got_results = !channels.is_empty();
                                }
                                "shorts" => {
                                    collect_short_renderers(&data, &mut videos, &mut seen_videos, 30);
                                    if videos.is_empty() {
                                        collect_video_renderers(&data, &mut videos, &mut seen_videos, 24);
                                    }
                                    got_results = !videos.is_empty();
                                }
                                _ => {
                                    collect_video_renderers(&data, &mut videos, &mut seen_videos, 30);
                                    got_results = videos.len() >= 8;
                                }
                            }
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
                                match filter {
                                    "channels" => {
                                        collect_channel_renderers(&data, &mut channels, &mut seen_channels, 24);
                                        got_results = !channels.is_empty();
                                    }
                                    "shorts" => {
                                        collect_short_renderers(&data, &mut videos, &mut seen_videos, 30);
                                        if videos.is_empty() {
                                            collect_video_renderers(&data, &mut videos, &mut seen_videos, 24);
                                        }
                                        got_results = !videos.is_empty();
                                    }
                                    _ => {
                                        collect_video_renderers(&data, &mut videos, &mut seen_videos, 30);
                                        got_results = videos.len() >= 8;
                                    }
                                }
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

    /// Fetches & caches a client-matched visitorData token via /youtubei/v1/visitor_id
    /// using that specific native client's identity (never leaks desktop WEB visitorData to mobile/VR).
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

    /// Probes a googlevideo stream URL at byte 0 AND (when large enough) mid-stream so
    /// SABR/403-trapped clients are rejected before playback starts.
    async fn probe_stream_live(&self, url: &str, ua: &str, content_len: Option<u64>) -> bool {
        let sep = if url.contains('?') { '&' } else { '?' };
        let head_url = format!("{url}{sep}range=0-65535");
        let head_ok = match self
            .http
            .get(&head_url)
            .header("User-Agent", ua)
            .timeout(Duration::from_secs(6))
            .send()
            .await
        {
            Ok(r) => r.status().is_success() || r.status().as_u16() == 206,
            Err(_) => false,
        };
        if !head_ok {
            return false;
        }

        // Secondary mid-stream probe catches clients that allow byte 0 but return HTTP 403 on seek
        if content_len.unwrap_or(0) > 2_500_000 {
            let mid_url = format!("{url}{sep}range=1048576-1114111");
            return match self
                .http
                .get(&mid_url)
                .header("User-Agent", ua)
                .timeout(Duration::from_secs(6))
                .send()
                .await
            {
                Ok(r) => r.status().is_success() || r.status().as_u16() == 206,
                Err(_) => false,
            };
        }

        true
    }

    /// Resolves direct unscrambled video & audio streams using a verified native client waterfall
    /// with client-matched visitorData and live 2-point HTTP 403 probing.
    pub async fn fetch_player(&self, video_id: &str) -> Result<PlayerManifest> {
        self.fetch_player_excluding(video_id, &[]).await
    }

    /// Same as `fetch_player`, but skips any clients listed in `exclude_clients` so the
    /// loopback media proxy can transparently rotate away from any client that returns HTTP 403 at runtime.
    pub async fn fetch_player_excluding(
        &self,
        video_id: &str,
        exclude_clients: &[String],
    ) -> Result<PlayerManifest> {
        struct NativeProfile<'a> {
            name: &'a str,
            api_client_name: &'a str,
            client_header: &'a str,
            version: &'a str,
            ua: &'a str,
            client_json: Value,
        }

        let profiles = [
            NativeProfile {
                name: "IOS",
                api_client_name: "IOS",
                client_header: "5",
                version: "20.10.4",
                ua: IOS_UA,
                client_json: json!({
                    "clientName": "IOS",
                    "clientVersion": "20.10.4",
                    "deviceMake": "Apple",
                    "deviceModel": "iPhone16,2",
                    "osName": "iPhone",
                    "osVersion": "18.3.2.22D82",
                    "hl": "en",
                    "gl": "US"
                }),
            },
            NativeProfile {
                name: "ANDROID_VR",
                api_client_name: "ANDROID_VR",
                client_header: "28",
                version: "1.60.19",
                ua: ANDROID_VR_UA,
                client_json: json!({
                    "clientName": "ANDROID_VR",
                    "clientVersion": "1.60.19",
                    "deviceMake": "Oculus",
                    "deviceModel": "Quest 3",
                    "androidSdkVersion": 32,
                    "osName": "Android",
                    "osVersion": "12L",
                    "hl": "en",
                    "gl": "US"
                }),
            },
            NativeProfile {
                name: "ANDROID",
                api_client_name: "ANDROID",
                client_header: "3",
                version: "20.10.38",
                ua: ANDROID_UA,
                client_json: json!({
                    "clientName": "ANDROID",
                    "clientVersion": "20.10.38",
                    "androidSdkVersion": 34,
                    "osName": "Android",
                    "osVersion": "14",
                    "hl": "en",
                    "gl": "US"
                }),
            },
            NativeProfile {
                name: "VISIONOS",
                api_client_name: "VISIONOS",
                client_header: "101",
                version: "1.02",
                ua: VISIONOS_UA,
                client_json: json!({
                    "clientName": "VISIONOS",
                    "clientVersion": "1.02",
                    "deviceMake": "Apple",
                    "deviceModel": "RealityDevice17,1",
                    "osName": "visionOS",
                    "osVersion": "2.0",
                    "hl": "en",
                    "gl": "US"
                }),
            },
            NativeProfile {
                name: "ANDROID_VR_FALLBACK",
                api_client_name: "ANDROID_VR",
                client_header: "28",
                version: "1.65.10",
                ua: ANDROID_VR_FALLBACK_UA,
                client_json: json!({
                    "clientName": "ANDROID_VR",
                    "clientVersion": "1.65.10",
                    "deviceMake": "Oculus",
                    "deviceModel": "Quest 3",
                    "androidSdkVersion": 32,
                    "osName": "Android",
                    "osVersion": "12L",
                    "hl": "en",
                    "gl": "US"
                }),
            },
        ];

        // Tuple: (json_payload, client_name, user_agent, allow_progressive)
        let mut chosen: Option<(Value, String, String, bool)> = None;
        let mut fallback_unverified: Option<(Value, String, String, bool)> = None;

        for profile in &profiles {
            if exclude_clients
                .iter()
                .any(|ex| ex.eq_ignore_ascii_case(profile.name))
            {
                continue;
            }

            let visitor_data = self
                .ensure_client_visitor_data(
                    profile.name,
                    profile.api_client_name,
                    profile.version,
                    profile.client_header,
                    profile.ua,
                )
                .await;

            let mut client_ctx = profile.client_json.clone();
            if !visitor_data.is_empty() {
                client_ctx["visitorData"] = Value::String(visitor_data.clone());
            }

            let payload = json!({
                "context": {
                    "client": client_ctx
                },
                "videoId": video_id,
                "contentCheckOk": true,
                "racyCheckOk": true
            });

            // Never send desktop Origin: https://www.youtube.com to native mobile/VR clients!
            let mut req = self
                .http
                .post(format!("{YOUTUBE_ORIGIN}/youtubei/v1/player?prettyPrint=false"))
                .header("X-YouTube-Client-Name", profile.client_header)
                .header("X-YouTube-Client-Version", profile.version)
                .header("User-Agent", profile.ua)
                .json(&payload);

            if !visitor_data.is_empty() {
                req = req.header("X-Goog-Visitor-Id", &visitor_data);
            }

            let Ok(resp) = req.send().await else {
                continue;
            };
            if !resp.status().is_success() {
                continue;
            }
            let Ok(json_val) = resp.json::<Value>().await else {
                continue;
            };

            let status = json_val["playabilityStatus"]["status"]
                .as_str()
                .unwrap_or("");
            if status != "OK" {
                continue;
            }

            let prog_candidate = json_val["streamingData"]["formats"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|f| {
                    f["url"].as_str().is_some()
                        && f["mimeType"]
                            .as_str()
                            .map(|m| m.contains("video/mp4") && m.contains("avc1"))
                            .unwrap_or(false)
                })
                .and_then(|f| {
                    Some((
                        f["url"].as_str()?.to_string(),
                        f["contentLength"].as_str().and_then(|s| s.parse::<u64>().ok()),
                    ))
                });

            let adap_candidate = json_val["streamingData"]["adaptiveFormats"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|f| {
                    f["url"].as_str().is_some()
                        && f["mimeType"]
                            .as_str()
                            .map(|m| m.contains("video/mp4") && m.contains("avc1"))
                            .unwrap_or(false)
                })
                .and_then(|f| {
                    Some((
                        f["url"].as_str()?.to_string(),
                        f["contentLength"].as_str().and_then(|s| s.parse::<u64>().ok()),
                    ))
                });

            let aud_candidate = json_val["streamingData"]["adaptiveFormats"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|f| {
                    f["url"].as_str().is_some()
                        && f["mimeType"]
                            .as_str()
                            .map(|m| m.starts_with("audio/mp4"))
                            .unwrap_or(false)
                })
                .and_then(|f| {
                    Some((
                        f["url"].as_str()?.to_string(),
                        f["contentLength"].as_str().and_then(|s| s.parse::<u64>().ok()),
                    ))
                });

            // Verify adaptive H.264 + audio (preferred for HD + Media Foundation GPU decode)
            let adap_ok = match (&adap_candidate, &aud_candidate) {
                (Some((vu, vl)), Some((au, al))) => {
                    let (v_ok, a_ok) = tokio::join!(
                        self.probe_stream_live(vu, profile.ua, *vl),
                        self.probe_stream_live(au, profile.ua, *al),
                    );
                    v_ok && a_ok
                }
                (Some((vu, vl)), None) => self.probe_stream_live(vu, profile.ua, *vl).await,
                _ => false,
            };

            let prog_ok = match &prog_candidate {
                Some((pu, pl)) => self.probe_stream_live(pu, profile.ua, *pl).await,
                None => false,
            };

            if adap_ok || prog_ok {
                chosen = Some((
                    json_val,
                    profile.name.to_string(),
                    profile.ua.to_string(),
                    prog_ok,
                ));
                break;
            } else if (adap_candidate.is_some()
                || prog_candidate.is_some()
                || json_val["streamingData"]["hlsManifestUrl"].as_str().is_some())
                && fallback_unverified.is_none()
            {
                fallback_unverified = Some((
                    json_val,
                    profile.name.to_string(),
                    profile.ua.to_string(),
                    prog_candidate.is_some(),
                ));
            }
        }

        let (response, client_used, user_agent, allow_progressive) =
            match chosen.or(fallback_unverified) {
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
                        .context("Failed to extract YouTube player JSON payload")?;
                    (
                        parsed,
                        "WEB_FALLBACK".to_string(),
                        DESKTOP_UA.to_string(),
                        true,
                    )
                }
            };

        let playability_status = response["playabilityStatus"]["status"]
            .as_str()
            .unwrap_or("UNKNOWN")
            .to_string();

        let hls_manifest_url = response["streamingData"]["hlsManifestUrl"]
            .as_str()
            .map(|s| s.to_string());

        let playback_tracking_url = response["playbackTracking"]["videostatsPlaybackUrl"]
            ["baseUrl"]
            .as_str()
            .map(|s| s.to_string());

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
            // Skip progressive formats when live probing proved progressive returns HTTP 403 on this client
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
                    let url_opt = f["url"].as_str().map(|s| s.to_string());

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

        // Prioritize Original audio over regional auto-dubs and deduplicate by (language, label)
        audio_tracks.sort_by_key(|t| {
            let orig_rank = if t.is_original { 0 } else { 1 };
            let en_rank = if t.language.to_lowercase().starts_with("en") {
                0
            } else {
                1
            };
            (orig_rank, en_rank)
        });

        // If HLS master playlist is present and adaptive audio tracks were empty, parse HLS tracks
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
                        let parsed = HlsMasterManifest::parse(&m3u8);
                        for t in parsed.audio_tracks {
                            audio_tracks.push(AudioTrackOption {
                                id: t.group_id,
                                label: if t.name.is_empty() {
                                    t.language.clone()
                                } else {
                                    t.name
                                },
                                language: t.language,
                                is_original: t.is_original,
                                content_length: None,
                                url: t.uri,
                            });
                        }
                    }
                }
            }
        }

        let mut seen_audio = HashSet::new();
        audio_tracks.retain(|t| {
            let key = format!("{}::{}", t.language.to_lowercase(), t.label.to_lowercase());
            seen_audio.insert(key)
        });

        Ok(PlayerManifest {
            metadata,
            playability_status,
            client_used,
            user_agent,
            hls_manifest_url,
            playback_tracking_url,
            formats,
            audio_tracks,
        })
    }
}

fn extract_json_string_field(html: &str, field: &str) -> Option<String> {
    let needle = format!("\"{field}\":\"");
    let start = html.find(&needle)? + needle.len();
    let rest = &html[start..];
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

fn extract_embedded_json(html: &str, marker: &str) -> Option<Value> {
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

fn url_encode_query(input: &str) -> String {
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

fn read_text(val: &Value) -> String {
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

fn collect_video_renderers(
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
                                .map(|s| s.to_string())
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
                                let rows = &meta["metadata"]["contentMetadataViewModel"]["metadataRows"];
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
                                let thumb = lvm["contentImage"]["thumbnailViewModel"]["image"]["sources"]
                                    .as_array()
                                    .and_then(|a| a.last())
                                    .and_then(|s| s["url"].as_str())
                                    .map(|s| s.to_string())
                                    .unwrap_or_else(|| {
                                        format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg")
                                    });
                                let duration = lvm["contentImage"]["thumbnailViewModel"]["overlays"]
                                    .as_array()
                                    .and_then(|ovs| {
                                        ovs.iter().find_map(|ov| {
                                            ov["thumbnailBottomOverlayViewModel"]["badges"][0]
                                                ["thumbnailBadgeViewModel"]["text"]
                                                .as_str()
                                                .map(|s| s.to_string())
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

fn normalize_https_url(url: &str) -> String {
    if url.starts_with("//") {
        format!("https:{url}")
    } else {
        url.to_string()
    }
}

fn find_channel_renderer<'a>(node: &'a Value) -> Option<&'a Value> {
    match node {
        Value::Object(map) => {
            if let Some(ch) = map.get("channelRenderer") {
                return Some(ch);
            }
            for v in map.values() {
                if let Some(found) = find_channel_renderer(v) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(arr) => {
            for item in arr {
                if let Some(found) = find_channel_renderer(item) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

fn format_seconds(total: u64) -> String {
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

fn parse_compact_count(label: &str) -> u64 {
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

fn find_like_button_title(node: &Value) -> Option<String> {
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
            for v in map.values() {
                if let Some(found) = find_like_button_title(v) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(arr) => arr.iter().find_map(find_like_button_title),
        _ => None,
    }
}

fn find_comment_count_text(node: &Value) -> Option<String> {
    match node {
        Value::Object(map) => {
            if let Some(hdr) = map.get("commentsEntryPointHeaderRenderer") {
                let c = read_text(&hdr["commentCount"]);
                if !c.is_empty() {
                    return Some(c);
                }
            }
            for v in map.values() {
                if let Some(found) = find_comment_count_text(v) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(arr) => arr.iter().find_map(find_comment_count_text),
        _ => None,
    }
}

fn find_comments_continuation_token(node: &Value) -> Option<String> {
    match node {
        Value::Object(map) => {
            let is_comments_section = map
                .get("targetId")
                .and_then(|v| v.as_str())
                == Some("comments-section")
                || map.get("sectionIdentifier").and_then(|v| v.as_str())
                    == Some("comment-item-section");
            if is_comments_section {
                return find_first_token(node);
            }
            for v in map.values() {
                if let Some(found) = find_comments_continuation_token(v) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(arr) => arr.iter().find_map(find_comments_continuation_token),
        _ => None,
    }
}

fn find_first_token(node: &Value) -> Option<String> {
    match node {
        Value::Object(map) => {
            if let Some(cmd) = map.get("continuationCommand") {
                if let Some(tok) = cmd["token"].as_str() {
                    if !tok.is_empty() {
                        return Some(tok.to_string());
                    }
                }
            }
            for v in map.values() {
                if let Some(found) = find_first_token(v) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(arr) => arr.iter().find_map(find_first_token),
        _ => None,
    }
}

fn extract_comments_from_next(root: &Value, limit: usize) -> Vec<VideoComment> {
    let mut out = Vec::new();
    if let Some(mutations) = root["frameworkUpdates"]["entityBatchUpdate"]["mutations"].as_array() {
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
            let author = payload["author"]["displayName"]
                .as_str()
                .unwrap_or("YouTube User")
                .to_string();
            let published = payload["properties"]["publishedTime"]
                .as_str()
                .unwrap_or("")
                .to_string();
            let likes = payload["toolbar"]["likeCountNotliked"]
                .as_str()
                .unwrap_or("")
                .trim()
                .to_string();
            let avatar_url = payload["author"]["avatarThumbnailUrl"]
                .as_str()
                .map(normalize_https_url)
                .unwrap_or_default();
            let id = payload["properties"]["commentId"]
                .as_str()
                .unwrap_or("")
                .to_string();

            out.push(VideoComment {
                id,
                author,
                text,
                published,
                likes,
                avatar_url,
            });
        }
    }
    out
}

fn collect_channel_renderers(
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
                            (String::new(), if !sub_raw.is_empty() { sub_raw } else { vid_raw })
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

fn collect_short_renderers(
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

fn parse_relative_age_minutes(published: &str) -> u64 {
    let lower = published.to_lowercase();
    let mut num: u64 = 0;
    let mut found_digit = false;
    for tok in lower.split_whitespace() {
        if let Ok(n) = tok.parse::<u64>() {
            num = n;
            found_digit = true;
            break;
        }
    }
    if !found_digit {
        return u64::MAX / 2;
    }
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
