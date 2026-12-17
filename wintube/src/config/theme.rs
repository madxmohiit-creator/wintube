use std::path::PathBuf;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::storage::db::Database;

fn default_true() -> bool {
    true
}

fn default_false() -> bool {
    false
}

fn default_dock_width() -> i32 {
    632
}

fn default_dock_height() -> i32 {
    58
}

fn default_caption_font_size() -> i32 {
    18
}

fn default_volume() -> f32 {
    1.0
}

fn default_eq_preset() -> i32 {
    0
}

fn default_break_interval_mins() -> i32 {
    45
}

pub fn default_download_dir() -> String {
    let mut dir = dirs::video_dir()
        .or_else(dirs::download_dir)
        .unwrap_or_else(|| PathBuf::from("."));
    dir.push("WinTube");
    dir.to_string_lossy().to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThemeSettings {
    pub preset_index: i32,
    pub vibrancy_mode: String,
    #[serde(default = "default_true")]
    pub ambient_mode: bool,
    #[serde(default = "default_dock_width")]
    pub dock_width: i32,
    #[serde(default = "default_dock_height")]
    pub dock_height: i32,
    #[serde(default = "default_true")]
    pub sponsorblock_enabled: bool,
    #[serde(default = "default_true")]
    pub sb_sponsor: bool,
    #[serde(default = "default_true")]
    pub sb_intro: bool,
    #[serde(default = "default_true")]
    pub sb_outro: bool,
    #[serde(default = "default_true")]
    pub sb_selfpromo: bool,
    #[serde(default = "default_true")]
    pub sb_interaction: bool,
    #[serde(default = "default_false")]
    pub dearrow_enabled: bool,
    #[serde(default = "default_true")]
    pub resume_playback: bool,
    #[serde(default = "default_false")]
    pub minimize_to_tray: bool,
    #[serde(default = "default_true")]
    pub history_enabled: bool,
    #[serde(default = "default_true")]
    pub autoplay_up_next: bool,
    #[serde(default = "default_false")]
    pub captions_enabled: bool,
    #[serde(default = "default_caption_font_size")]
    pub caption_font_size: i32,
    #[serde(default = "default_volume")]
    pub volume: f32,
    #[serde(default = "default_eq_preset")]
    pub eq_preset: i32,
    #[serde(default = "default_false")]
    pub loudness_norm: bool,
    #[serde(default = "default_download_dir")]
    pub download_dir: String,
    #[serde(default = "default_false")]
    pub focus_mode: bool,
    #[serde(default = "default_break_interval_mins")]
    pub break_interval_mins: i32,
    #[serde(default = "default_false")]
    pub night_care_enabled: bool,
    #[serde(default = "default_true")]
    pub chime_enabled: bool,
}

impl Default for ThemeSettings {
    fn default() -> Self {
        Self {
            preset_index: 1,
            vibrancy_mode: "mica".to_string(),
            ambient_mode: true,
            dock_width: default_dock_width(),
            dock_height: default_dock_height(),
            sponsorblock_enabled: true,
            sb_sponsor: true,
            sb_intro: true,
            sb_outro: true,
            sb_selfpromo: true,
            sb_interaction: true,
            dearrow_enabled: false,
            resume_playback: true,
            minimize_to_tray: false,
            history_enabled: true,
            autoplay_up_next: true,
            captions_enabled: false,
            caption_font_size: default_caption_font_size(),
            volume: default_volume(),
            eq_preset: default_eq_preset(),
            loudness_norm: false,
            download_dir: default_download_dir(),
            focus_mode: false,
            break_interval_mins: default_break_interval_mins(),
            night_care_enabled: false,
            chime_enabled: true,
        }
    }
}

impl ThemeSettings {
    pub fn load(db: &Database) -> Result<Self> {
        if let Some(raw) = db.get_setting("theme_settings")? {
            if let Ok(mut parsed) = serde_json::from_str::<Self>(&raw) {
                if parsed.download_dir.trim().is_empty() {
                    parsed.download_dir = default_download_dir();
                }
                return Ok(parsed);
            }
        }
        Ok(Self::default())
    }

    pub fn save(&self, db: &Database) -> Result<()> {
        let json = serde_json::to_string(self)?;
        db.set_setting("theme_settings", &json)
    }

    #[allow(dead_code)]
    pub fn active_sponsorblock_categories(&self) -> Vec<&'static str> {
        let mut cats = Vec::new();
        if self.sb_sponsor {
            cats.push("sponsor");
        }
        if self.sb_intro {
            cats.push("intro");
        }
        if self.sb_outro {
            cats.push("outro");
        }
        if self.sb_selfpromo {
            cats.push("selfpromo");
        }
        if self.sb_interaction {
            cats.push("interaction");
        }
        cats
    }
}
