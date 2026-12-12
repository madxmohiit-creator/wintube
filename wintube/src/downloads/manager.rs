use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use futures_util::StreamExt;
use slint::Weak;
use tokio::fs::OpenOptions;
use tokio::io::AsyncWriteExt;
use tokio::runtime::Runtime;

use crate::innertube::client::InnerTubeClient;
use crate::innertube::models::VideoMetadata;
use crate::storage::db::{Database, StoredDownload};
use crate::{refresh_downloads_ui, AppWindow};

pub struct DownloadManager {
    rt: Arc<Runtime>,
    db: Arc<Database>,
    client: Arc<InnerTubeClient>,
    ui_weak: Weak<AppWindow>,
    paused_ids: Arc<Mutex<HashMap<String, bool>>>,
}

impl DownloadManager {
    pub fn new(
        rt: Arc<Runtime>,
        db: Arc<Database>,
        client: Arc<InnerTubeClient>,
        ui_weak: Weak<AppWindow>,
    ) -> Self {
        Self {
            rt,
            db,
            client,
            ui_weak,
            paused_ids: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn enqueue(&self, video_id: String, metadata: Option<VideoMetadata>) {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let id = format!("dl-{nanos}");
        let mut target_dir = dirs::video_dir().unwrap_or_else(|| PathBuf::from("."));
        target_dir.push("WinTube");
        let _ = std::fs::create_dir_all(&target_dir);

        let title = metadata
            .as_ref()
            .map(|m| m.title.clone())
            .unwrap_or_else(|| video_id.clone());
        let channel = metadata
            .as_ref()
            .map(|m| m.channel.clone())
            .unwrap_or_else(|| "YouTube".to_string());

        let file_path = target_dir
            .join(format!("{video_id}.mp4"))
            .to_string_lossy()
            .to_string();

        let mut record = StoredDownload {
            id: id.clone(),
            video_id: video_id.clone(),
            title,
            channel,
            quality: "HD MP4".to_string(),
            format: "MP4".to_string(),
            status: "downloading".to_string(),
            progress: 0.0,
            speed_text: "Connecting...".to_string(),
            size_text: "—".to_string(),
            file_path: file_path.clone(),
        };

        let _ = self.db.upsert_download(&record);
        self.notify_ui();

        let db = self.db.clone();
        let client = self.client.clone();
        let ui_weak = self.ui_weak.clone();
        let paused_map = self.paused_ids.clone();

        self.rt.spawn(async move {
            let manifest = match client.fetch_player(&video_id).await {
                Ok(m) => m,
                Err(_) => {
                    record.status = "failed".to_string();
                    let _ = db.upsert_download(&record);
                    notify_ui_handle(&ui_weak, &db);
                    return;
                }
            };

            let stream_url = manifest
                .formats
                .iter()
                .find(|f| {
                    f.url.is_some()
                        && f.mime_type.contains("video/mp4")
                        && f.codecs.contains("avc1")
                })
                .or_else(|| manifest.formats.iter().find(|f| f.url.is_some()))
                .and_then(|f| f.url.clone());

            let Some(stream_url) = stream_url else {
                record.status = "failed".to_string();
                let _ = db.upsert_download(&record);
                notify_ui_handle(&ui_weak, &db);
                return;
            };

            let Ok(response) = client
                .http_client()
                .get(&stream_url)
                .header("User-Agent", &manifest.user_agent)
                .send()
                .await
            else {
                record.status = "failed".to_string();
                let _ = db.upsert_download(&record);
                notify_ui_handle(&ui_weak, &db);
                return;
            };

            let total_bytes = response.content_length().unwrap_or(1);
            record.size_text = format!("{:.1} MB", total_bytes as f64 / 1_048_576.0);

            let Ok(mut file) = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&file_path)
                .await
            else {
                record.status = "failed".to_string();
                let _ = db.upsert_download(&record);
                notify_ui_handle(&ui_weak, &db);
                return;
            };

            let mut stream = response.bytes_stream();
            let mut downloaded: u64 = 0;

            while let Some(chunk_res) = stream.next().await {
                while paused_map
                    .lock()
                    .ok()
                    .and_then(|m| m.get(&id).copied())
                    .unwrap_or(false)
                {
                    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                }

                if let Ok(chunk) = chunk_res {
                    if file.write_all(&chunk).await.is_err() {
                        record.status = "failed".to_string();
                        break;
                    }
                    downloaded += chunk.len() as u64;
                    record.progress = (downloaded as f64 / total_bytes as f64).min(1.0);
                    let _ = db.upsert_download(&record);
                    notify_ui_handle(&ui_weak, &db);
                }
            }

            if record.status != "failed" {
                record.status = "completed".to_string();
                record.progress = 1.0;
                record.speed_text = "Saved offline".to_string();
            }
            let _ = db.upsert_download(&record);
            notify_ui_handle(&ui_weak, &db);
        });
    }

    pub fn toggle_pause(&self, id: &str) {
        if let Ok(mut map) = self.paused_ids.lock() {
            let entry = map.entry(id.to_string()).or_insert(false);
            *entry = !*entry;
        }
        self.notify_ui();
    }

    pub fn remove(&self, id: &str) {
        let _ = self.db.remove_download(id);
        self.notify_ui();
    }

    fn notify_ui(&self) {
        notify_ui_handle(&self.ui_weak, &self.db);
    }
}

fn notify_ui_handle(ui_weak: &Weak<AppWindow>, db: &Arc<Database>) {
    let ui_c = ui_weak.clone();
    let db_c = db.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(app) = ui_c.upgrade() {
            refresh_downloads_ui(&app, &db_c);
        }
    });
}
