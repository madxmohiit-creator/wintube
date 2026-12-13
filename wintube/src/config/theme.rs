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
            resume_playback: true,
            minimize_to_tray: false,
            history_enabled: true,
            autoplay_up_next: true,
            captions_enabled: false,
            caption_font_size: default_caption_font_size(),
            volume: default_volume(),
        }
    }
}

impl ThemeSettings {
    pub fn load(db: &Database) -> Result<Self> {
        if let Some(raw) = db.get_setting("theme_settings")? {
            if let Ok(parsed) = serde_json::from_str::<Self>(&raw) {
                return Ok(parsed);
            }
        }
        Ok(Self::default())
    }

    pub fn save(&self, db: &Database) -> Result<()> {
        let json = serde_json::to_string(self)?;
        db.set_setting("theme_settings", &json)
    }
}
