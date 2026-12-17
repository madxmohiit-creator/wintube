use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Result;
use parking_lot::Mutex;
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
    #[serde(default)]
    pub duration: String,
    #[serde(default)]
    pub thumbnail_url: String,
    pub watch_count: u32,
    pub last_watched_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredSubscription {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub handle: String,
    #[serde(default)]
    pub avatar_url: String,
    pub subscribed_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct StoreData {
    playlists: Vec<PlaylistRecord>,
    downloads: Vec<StoredDownload>,
    watch_history: Vec<WatchHistoryEntry>,
    #[serde(default)]
    search_history: Vec<String>,
    #[serde(default)]
    subscriptions: Vec<StoredSubscription>,
    #[serde(default)]
    resume_positions: HashMap<String, u64>,
    settings: HashMap<String, String>,
}

/// Pure-Rust atomic local JSON store (zero C/SQLite build requirements).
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
            fs::copy(&tmp_path, &self.path)?;
            let _ = fs::remove_file(&tmp_path);
        }
        Ok(())
    }

    pub fn create_playlist(&self, name: &str, description: &str) -> Result<String> {
        let id = next_id("pl");
        let mut g = self.state.lock();
        g.playlists.insert(
            0,
            PlaylistRecord {
                id: id.clone(),
                name: name.to_string(),
                description: description.to_string(),
                created_at: now_secs(),
                video_ids: Vec::new(),
            },
        );
        self.persist_locked(&g)?;
        Ok(id)
    }

    pub fn delete_playlist(&self, id: &str) -> Result<()> {
        let mut g = self.state.lock();
        g.playlists.retain(|p| p.id != id);
        self.persist_locked(&g)
    }

    pub fn add_video_to_default_playlist(&self, video_id: &str) -> Result<()> {
        let mut g = self.state.lock();
        if g.playlists.is_empty() {
            g.playlists.push(PlaylistRecord {
                id: next_id("pl"),
                name: "Saved".to_string(),
                description: String::new(),
                created_at: now_secs(),
                video_ids: Vec::new(),
            });
        }
        if let Some(first) = g.playlists.first_mut() {
            if !first.video_ids.iter().any(|v| v == video_id) {
                first.video_ids.push(video_id.to_string());
            }
        }
        self.persist_locked(&g)
    }

    pub fn list_playlists(&self) -> Result<Vec<StoredPlaylist>> {
        let g = self.state.lock();
        let mut list = g.playlists.clone();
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
        let g = self.state.lock();
        Ok(g.playlists
            .iter()
            .find(|p| p.id == playlist_id)
            .map(|p| p.video_ids.clone())
            .unwrap_or_default())
    }

    pub fn upsert_download(&self, item: &StoredDownload) -> Result<()> {
        let mut g = self.state.lock();
        if let Some(existing) = g.downloads.iter_mut().find(|d| d.id == item.id) {
            *existing = item.clone();
        } else {
            g.downloads.insert(0, item.clone());
        }
        self.persist_locked(&g)
    }

    pub fn remove_download(&self, id: &str) -> Result<()> {
        let mut g = self.state.lock();
        g.downloads.retain(|d| d.id != id);
        self.persist_locked(&g)
    }

    pub fn list_downloads(&self) -> Result<Vec<StoredDownload>> {
        Ok(self.state.lock().downloads.clone())
    }

    pub fn find_completed_download(&self, video_id: &str) -> Result<Option<StoredDownload>> {
        Ok(self
            .state
            .lock()
            .downloads
            .iter()
            .find(|d| d.video_id == video_id && d.status == "completed")
            .cloned())
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<String>> {
        Ok(self.state.lock().settings.get(key).cloned())
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        let mut g = self.state.lock();
        g.settings.insert(key.to_string(), value.to_string());
        self.persist_locked(&g)
    }

    pub fn record_watch(
        &self,
        video_id: &str,
        title: &str,
        channel: &str,
        duration: &str,
        thumbnail_url: &str,
    ) -> Result<()> {
        let now = now_secs();
        let mut g = self.state.lock();
        if let Some(existing) = g.watch_history.iter_mut().find(|h| h.video_id == video_id) {
            existing.title = title.to_string();
            existing.channel = channel.to_string();
            if !duration.is_empty() {
                existing.duration = duration.to_string();
            }
            if !thumbnail_url.is_empty() {
                existing.thumbnail_url = thumbnail_url.to_string();
            }
            existing.watch_count = existing.watch_count.saturating_add(1);
            existing.last_watched_at = now;
        } else {
            g.watch_history.push(WatchHistoryEntry {
                video_id: video_id.to_string(),
                title: title.to_string(),
                channel: channel.to_string(),
                duration: duration.to_string(),
                thumbnail_url: if thumbnail_url.is_empty() {
                    format!("https://i.ytimg.com/vi/{video_id}/hqdefault.jpg")
                } else {
                    thumbnail_url.to_string()
                },
                watch_count: 1,
                last_watched_at: now,
            });
        }
        g.watch_history
            .sort_by(|a, b| b.last_watched_at.cmp(&a.last_watched_at));
        g.watch_history.truncate(200);
        self.persist_locked(&g)
    }

    pub fn recent_watch_history(&self, limit: usize) -> Result<Vec<WatchHistoryEntry>> {
        let mut entries = self.state.lock().watch_history.clone();
        entries.sort_by(|a, b| b.last_watched_at.cmp(&a.last_watched_at));
        entries.truncate(limit);
        Ok(entries)
    }

    pub fn channel_affinities(&self) -> Result<HashMap<String, u32>> {
        let g = self.state.lock();
        let mut map: HashMap<String, u32> = HashMap::new();
        for entry in &g.watch_history {
            if !entry.channel.is_empty() {
                *map.entry(entry.channel.to_lowercase()).or_insert(0) += entry.watch_count;
            }
        }
        Ok(map)
    }

    pub fn clear_watch_history(&self) -> Result<()> {
        let mut g = self.state.lock();
        g.watch_history.clear();
        self.persist_locked(&g)
    }

    pub fn watch_history_count(&self) -> Result<usize> {
        Ok(self.state.lock().watch_history.len())
    }

    // ---- Search History ----
    pub fn record_search(&self, query: &str) -> Result<()> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        let mut g = self.state.lock();
        g.search_history
            .retain(|q| !q.eq_ignore_ascii_case(trimmed));
        g.search_history.insert(0, trimmed.to_string());
        g.search_history.truncate(16);
        self.persist_locked(&g)
    }

    pub fn list_search_history(&self, limit: usize) -> Vec<String> {
        self.state
            .lock()
            .search_history
            .iter()
            .take(limit)
            .cloned()
            .collect()
    }

    pub fn remove_search_history(&self, query: &str) -> Result<()> {
        let mut g = self.state.lock();
        g.search_history.retain(|q| !q.eq_ignore_ascii_case(query));
        self.persist_locked(&g)
    }

    pub fn clear_search_history(&self) -> Result<()> {
        let mut g = self.state.lock();
        g.search_history.clear();
        self.persist_locked(&g)
    }

    // ---- Local Offline Subscriptions ----
    pub fn toggle_subscription(
        &self,
        id: &str,
        name: &str,
        handle: &str,
        avatar_url: &str,
    ) -> Result<bool> {
        let key_name = name.trim();
        if key_name.is_empty() && id.trim().is_empty() {
            return Ok(false);
        }
        let mut g = self.state.lock();
        if let Some(pos) = g.subscriptions.iter().position(|s| {
            (!id.is_empty() && s.id == id) || (!key_name.is_empty() && s.name.eq_ignore_ascii_case(key_name))
        }) {
            g.subscriptions.remove(pos);
            self.persist_locked(&g)?;
            return Ok(false);
        }

        g.subscriptions.insert(
            0,
            StoredSubscription {
                id: id.to_string(),
                name: if key_name.is_empty() {
                    id.to_string()
                } else {
                    key_name.to_string()
                },
                handle: handle.to_string(),
                avatar_url: avatar_url.to_string(),
                subscribed_at: now_secs(),
            },
        );
        self.persist_locked(&g)?;
        Ok(true)
    }

    pub fn is_subscribed(&self, id: &str, name: &str) -> bool {
        let g = self.state.lock();
        g.subscriptions.iter().any(|s| {
            (!id.is_empty() && s.id == id)
                || (!name.is_empty() && s.name.eq_ignore_ascii_case(name))
        })
    }

    pub fn list_subscriptions(&self) -> Vec<StoredSubscription> {
        self.state.lock().subscriptions.clone()
    }

    // ---- Resume Playback Positions ----
    pub fn save_resume_position(&self, video_id: &str, secs: u64) -> Result<()> {
        if video_id.is_empty() {
            return Ok(());
        }
        let mut g = self.state.lock();
        if secs < 5 {
            g.resume_positions.remove(video_id);
        } else {
            g.resume_positions.insert(video_id.to_string(), secs);
            if g.resume_positions.len() > 250 {
                if let Some(first_key) = g.resume_positions.keys().next().cloned() {
                    g.resume_positions.remove(&first_key);
                }
            }
        }
        self.persist_locked(&g)
    }

    pub fn get_resume_position(&self, video_id: &str) -> Option<u64> {
        self.state.lock().resume_positions.get(video_id).copied()
    }

    pub fn clear_resume_position(&self, video_id: &str) -> Result<()> {
        let mut g = self.state.lock();
        if g.resume_positions.remove(video_id).is_some() {
            self.persist_locked(&g)?;
        }
        Ok(())
    }

    pub fn clear_all_resume_positions(&self) -> Result<()> {
        let mut g = self.state.lock();
        g.resume_positions.clear();
        self.persist_locked(&g)
    }

    // ---- Backup & Restore (JSON Export / Import) ----
    pub fn default_backup_path() -> PathBuf {
        dirs::document_dir()
            .or_else(dirs::data_local_dir)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("WinTube")
            .join("WinTube_Backup.json")
    }

    pub fn export_backup_to(&self, path: &std::path::Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let g = self.state.lock();
        let serialized = serde_json::to_string_pretty(&*g)?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, serialized)?;
        let _ = fs::rename(&tmp, path).or_else(|_| fs::copy(&tmp, path).map(|_| ()));
        let _ = fs::remove_file(&tmp);
        Ok(())
    }

    pub fn import_backup_from(&self, path: &std::path::Path) -> Result<(usize, usize)> {
        let raw = fs::read_to_string(path)?;
        let incoming: StoreData = serde_json::from_str(&raw)?;
        let mut g = self.state.lock();
        g.playlists = incoming.playlists;
        g.subscriptions = incoming.subscriptions;
        g.watch_history = incoming.watch_history;
        g.search_history = incoming.search_history;
        g.resume_positions = incoming.resume_positions;
        if !incoming.settings.is_empty() {
            g.settings = incoming.settings;
        }
        if !incoming.downloads.is_empty() && g.downloads.is_empty() {
            g.downloads = incoming.downloads;
        }
        let pl_count = g.playlists.len();
        let sub_count = g.subscriptions.len();
        self.persist_locked(&g)?;
        Ok((pl_count, sub_count))
    }
}
