use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::storage::db::Database;

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThemeSettings {
    pub preset_index: i32,
    pub vibrancy_mode: String,
    #[serde(default = "default_true")]
    pub ambient_mode: bool,
}

impl Default for ThemeSettings {
    fn default() -> Self {
        Self {
            preset_index: 0,
            vibrancy_mode: "solid".to_string(),
            ambient_mode: true,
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
