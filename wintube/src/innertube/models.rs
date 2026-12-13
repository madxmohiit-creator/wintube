use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VideoMetadata {
    pub id: String,
    pub title: String,
    pub channel: String,
    pub duration: String,
    pub views: String,
    pub published: String,
    pub category: String,
    pub thumbnail_url: String,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StreamFormat {
    pub itag: u32,
    pub quality_label: String,
    pub mime_type: String,
    pub codecs: String,
    pub bitrate: u64,
    pub fps: Option<u32>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub content_length: Option<u64>,
    #[serde(default)]
    pub is_progressive: bool,
    pub url: Option<String>,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct AudioTrackOption {
    pub id: String,
    pub label: String,
    pub language: String,
    pub is_original: bool,
    pub content_length: Option<u64>,
    pub url: String,
}

#[derive(Debug, Clone)]
pub struct CaptionTrack {
    pub label: String,
    pub language: String,
    pub base_url: String,
}

#[derive(Debug, Clone)]
pub struct CaptionCue {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

#[derive(Debug, Clone)]
pub struct SponsorSegment {
    pub category: String,
    pub start_secs: f64,
    pub end_secs: f64,
}

#[derive(Debug, Clone)]
pub struct VideoChapter {
    pub title: String,
    pub start_secs: u64,
    pub time_text: String,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct PlayerManifest {
    pub metadata: VideoMetadata,
    pub playability_status: String,
    pub client_used: String,
    pub user_agent: String,
    pub hls_manifest_url: Option<String>,
    pub playback_tracking_url: Option<String>,
    pub formats: Vec<StreamFormat>,
    pub audio_tracks: Vec<AudioTrackOption>,
    pub caption_tracks: Vec<CaptionTrack>,
}

#[derive(Debug, Clone, Default)]
pub struct ChannelProfile {
    pub id: String,
    pub name: String,
    pub handle: String,
    pub subscribers: String,
    pub description: String,
    pub avatar_url: String,
    pub banner_url: String,
}

#[derive(Debug, Clone, Default)]
pub struct VideoComment {
    pub id: String,
    pub author: String,
    pub text: String,
    pub published: String,
    pub likes: String,
    pub avatar_url: String,
}

#[derive(Debug, Clone, Default)]
pub struct VideoEngagement {
    pub likes: u64,
    pub dislikes: u64,
    pub like_text: String,
    pub dislike_text: String,
    pub like_ratio: f32,
    pub comment_count_text: String,
    pub comments: Vec<VideoComment>,
}
