use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Result;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredPlaylist {
    pub id: String,
    pub name: String,
    pub description: String,
    pub video_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PlaylistRecord {
    id: String,
    name: String,
    description: String,
    created_at: i64,
    video_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredDownload {
    pub id: String,
    pub video_id: String,
    pub title: String,
    pub channel: String,
    pub quality: String,
    pub format: String,
    pub status: String,
    pub progress: f64,
    pub speed_text: String,
    pub size_text: String,
    pub file_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatchHistoryEntry {
    pub video_id: String,
    pub title: String,
    pub channel: String,
    pub watch_count: u32,
    pub last_watched_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct StoreData {
    playlists: Vec<PlaylistRecord>,
    downloads: Vec<StoredDownload>,
    watch_history: Vec<WatchHistoryEntry>,
    settings: HashMap<String, String>,
}

/// 100% pure-Rust atomic persistent local store (zero C/SQLite compilation required).
pub struct Database {
    path: PathBuf,
    state: Mutex<StoreData>,
}

fn next_id(prefix: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{prefix}-{nanos}")
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

impl Database {
    pub fn open_default() -> Result<Self> {
        let mut dir = dirs::data_local_dir().unwrap_or_else(|| PathBuf::from("."));
        dir.push("WinTube");
        fs::create_dir_all(&dir)?;

        let path = dir.join("wintube_store.json");
        let data = if path.exists() {
            fs::read_to_string(&path)
                .ok()
                .and_then(|raw| serde_json::from_str::<StoreData>(&raw).ok())
                .unwrap_or_default()
        } else {
            StoreData::default()
        };

        Ok(Self {
            path,
            state: Mutex::new(data),
        })
    }

    fn persist_locked(&self, data: &StoreData) -> Result<()> {
        let serialized = serde_json::to_vec_pretty(data)?;
        let tmp_path = self.path.with_extension("json.tmp");
        fs::write(&tmp_path, serialized)?;
        if fs::rename(&tmp_path, &self.path).is_err() {
            // Fallback on Windows if destination file is briefly locked
            fs::copy(&tmp_path, &self.path)?;
            let _ = fs::remove_file(&tmp_path);
        }
        Ok(())
    }

    pub fn create_playlist(&self, name: &str, description: &str) -> Result<String> {
        let id = next_id("pl");
        let mut guard = self.state.lock().unwrap();
        guard.playlists.insert(
            0,
            PlaylistRecord {
                id: id.clone(),
                name: name.to_string(),
                description: description.to_string(),
                created_at: now_secs(),
                video_ids: Vec::new(),
            },
        );
        self.persist_locked(&guard)?;
        Ok(id)
    }

    pub fn delete_playlist(&self, id: &str) -> Result<()> {
        let mut guard = self.state.lock().unwrap();
        guard.playlists.retain(|p| p.id != id);
        self.persist_locked(&guard)?;
        Ok(())
    }

    pub fn add_video_to_default_playlist(&self, video_id: &str) -> Result<()> {
        let mut guard = self.state.lock().unwrap();
        if guard.playlists.is_empty() {
            guard.playlists.push(PlaylistRecord {
                id: next_id("pl"),
                name: "Saved".to_string(),
                description: String::new(),
                created_at: now_secs(),
                video_ids: Vec::new(),
            });
        }
        if let Some(first) = guard.playlists.first_mut() {
            if !first.video_ids.iter().any(|v| v == video_id) {
                first.video_ids.push(video_id.to_string());
            }
        }
        self.persist_locked(&guard)?;
        Ok(())
    }

    pub fn list_playlists(&self) -> Result<Vec<StoredPlaylist>> {
        let guard = self.state.lock().unwrap();
        let mut list = guard.playlists.clone();
        list.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        Ok(list
            .into_iter()
            .map(|p| StoredPlaylist {
                id: p.id,
                name: p.name,
                description: p.description,
                video_count: p.video_ids.len(),
            })
            .collect())
    }

    pub fn list_playlist_videos(&self, playlist_id: &str) -> Result<Vec<String>> {
        let guard = self.state.lock().unwrap();
        Ok(guard
            .playlists
            .iter()
            .find(|p| p.id == playlist_id)
            .map(|p| p.video_ids.clone())
            .unwrap_or_default())
    }

    pub fn upsert_download(&self, item: &StoredDownload) -> Result<()> {
        let mut guard = self.state.lock().unwrap();
        if let Some(existing) = guard.downloads.iter_mut().find(|d| d.id == item.id) {
            *existing = item.clone();
        } else {
            guard.downloads.insert(0, item.clone());
        }
        self.persist_locked(&guard)?;
        Ok(())
    }

    pub fn remove_download(&self, id: &str) -> Result<()> {
        let mut guard = self.state.lock().unwrap();
        guard.downloads.retain(|d| d.id != id);
        self.persist_locked(&guard)?;
        Ok(())
    }

    pub fn list_downloads(&self) -> Result<Vec<StoredDownload>> {
        let guard = self.state.lock().unwrap();
        Ok(guard.downloads.clone())
    }

    pub fn find_completed_download_path(&self, video_id: &str) -> Result<Option<String>> {
        let guard = self.state.lock().unwrap();
        Ok(guard
            .downloads
            .iter()
            .find(|d| d.video_id == video_id && d.status == "completed")
            .map(|d| d.file_path.clone()))
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<String>> {
        let guard = self.state.lock().unwrap();
        Ok(guard.settings.get(key).cloned())
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        let mut guard = self.state.lock().unwrap();
        guard.settings.insert(key.to_string(), value.to_string());
        self.persist_locked(&guard)?;
        Ok(())
    }

    pub fn record_watch(&self, video_id: &str, title: &str, channel: &str) -> Result<()> {
        let now = now_secs();
        let mut guard = self.state.lock().unwrap();
        if let Some(existing) = guard
            .watch_history
            .iter_mut()
            .find(|h| h.video_id == video_id)
        {
            existing.title = title.to_string();
            existing.channel = channel.to_string();
            existing.watch_count = existing.watch_count.saturating_add(1);
            existing.last_watched_at = now;
        } else {
            guard.watch_history.push(WatchHistoryEntry {
                video_id: video_id.to_string(),
                title: title.to_string(),
                channel: channel.to_string(),
                watch_count: 1,
                last_watched_at: now,
            });
        }
        guard
            .watch_history
            .sort_by(|a, b| b.last_watched_at.cmp(&a.last_watched_at));
        guard.watch_history.truncate(200);
        self.persist_locked(&guard)?;
        Ok(())
    }

    pub fn recent_watch_history(&self, limit: usize) -> Result<Vec<WatchHistoryEntry>> {
        let guard = self.state.lock().unwrap();
        let mut entries = guard.watch_history.clone();
        entries.sort_by(|a, b| b.last_watched_at.cmp(&a.last_watched_at));
        entries.truncate(limit);
        Ok(entries)
    }

    pub fn channel_affinities(&self) -> Result<HashMap<String, u32>> {
        let guard = self.state.lock().unwrap();
        let mut map: HashMap<String, u32> = HashMap::new();
        for entry in &guard.watch_history {
            if !entry.channel.is_empty() {
                *map.entry(entry.channel.to_lowercase()).or_insert(0) += entry.watch_count;
            }
        }
        Ok(map)
    }

    pub fn clear_watch_history(&self) -> Result<()> {
        let mut guard = self.state.lock().unwrap();
        guard.watch_history.clear();
        self.persist_locked(&guard)?;
        Ok(())
    }

    pub fn watch_history_count(&self) -> Result<usize> {
        let guard = self.state.lock().unwrap();
        Ok(guard.watch_history.len())
    }
}
