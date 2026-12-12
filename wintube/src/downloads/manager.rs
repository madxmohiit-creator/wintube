use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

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
    cancelled_ids: Arc<Mutex<HashSet<String>>>,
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
            cancelled_ids: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    pub fn enqueue(&self, video_id: String, metadata: Option<VideoMetadata>) {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let id = format!("dl-{nanos}");
        let mut target_dir = dirs::video_dir()
            .or_else(dirs::download_dir)
            .unwrap_or_else(|| PathBuf::from("."));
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
            quality: "MP4".to_string(),
            format: "MP4".to_string(),
            status: "downloading".to_string(),
            progress: 0.0,
            speed_text: "Resolving stream...".to_string(),
            size_text: "—".to_string(),
            file_path: file_path.clone(),
        };

        let _ = self.db.upsert_download(&record);
        self.notify_ui();

        let db = self.db.clone();
        let client = self.client.clone();
        let ui_weak = self.ui_weak.clone();
        let paused_map = self.paused_ids.clone();
        let cancelled_set = self.cancelled_ids.clone();

        self.rt.spawn(async move {
            let manifest = match client.fetch_player(&video_id).await {
                Ok(m) => m,
                Err(_) => {
                    record.status = "failed".to_string();
                    record.speed_text = "Could not resolve YouTube stream".to_string();
                    let _ = db.upsert_download(&record);
                    notify_ui_handle(&ui_weak, &db);
                    return;
                }
            };

            // Prefer progressive muxed MP4 (video + audio together in one playable .mp4),
            // then fall back to adaptive H.264 MP4, then any direct MP4 URL.
            let chosen_fmt = manifest
                .formats
                .iter()
                .find(|f| {
                    f.url.is_some()
                        && f.is_progressive
                        && f.mime_type.contains("video/mp4")
                        && f.codecs.contains("avc1")
                })
                .or_else(|| {
                    manifest.formats.iter().find(|f| {
                        f.url.is_some()
                            && f.mime_type.contains("video/mp4")
                            && f.codecs.contains("avc1")
                    })
                })
                .or_else(|| {
                    manifest
                        .formats
                        .iter()
                        .find(|f| f.url.is_some() && f.mime_type.contains("video/mp4"))
                })
                .or_else(|| manifest.formats.iter().find(|f| f.url.is_some()));

            let Some(fmt) = chosen_fmt else {
                record.status = "failed".to_string();
                record.speed_text = "No downloadable MP4 stream".to_string();
                let _ = db.upsert_download(&record);
                notify_ui_handle(&ui_weak, &db);
                return;
            };

            let Some(stream_url) = fmt.url.clone() else {
                record.status = "failed".to_string();
                record.speed_text = "Stream URL unavailable".to_string();
                let _ = db.upsert_download(&record);
                notify_ui_handle(&ui_weak, &db);
                return;
            };

            record.quality = fmt.quality_label.clone();
            let _ = db.upsert_download(&record);
            notify_ui_handle(&ui_weak, &db);

            let Ok(mut file) = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&file_path)
                .await
            else {
                record.status = "failed".to_string();
                record.speed_text = "Cannot write to Videos\\WinTube".to_string();
                let _ = db.upsert_download(&record);
                notify_ui_handle(&ui_weak, &db);
                return;
            };

            // Download in 2 MB Range chunks to avoid YouTube throttling and support clean pause/resume
            const CHUNK_SIZE: u64 = 2_097_152;
            let mut offset: u64 = 0;
            let mut total_bytes: Option<u64> = fmt.content_length;
            let mut last_ui_push = Instant::now();
            let started_at = Instant::now();

            loop {
                if cancelled_set
                    .lock()
                    .ok()
                    .map(|s| s.contains(&id))
                    .unwrap_or(false)
                {
                    let _ = tokio::fs::remove_file(&file_path).await;
                    return;
                }

                if let Some(total) = total_bytes {
                    if offset >= total && total > 0 {
                        break;
                    }
                }

                let end = match total_bytes {
                    Some(total) if total > 0 => (offset + CHUNK_SIZE - 1).min(total - 1),
                    _ => offset + CHUNK_SIZE - 1,
                };

                let response = match client
                    .http_client()
                    .get(&stream_url)
                    .header("User-Agent", &manifest.user_agent)
                    .header("Range", format!("bytes={offset}-{end}"))
                    .timeout(Duration::from_secs(60))
                    .send()
                    .await
                {
                    Ok(r) => r,
                    Err(_) => {
                        record.status = "failed".to_string();
                        record.speed_text = "Network error while downloading".to_string();
                        break;
                    }
                };

                let status = response.status();
                if !status.is_success() && status.as_u16() != 206 {
                    record.status = "failed".to_string();
                    record.speed_text = format!("Stream rejected (HTTP {})", status.as_u16());
                    break;
                }

                if let Some(cr_total) = response
                    .headers()
                    .get("content-range")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.rsplit('/').next())
                    .and_then(|n| n.trim().parse::<u64>().ok())
                {
                    total_bytes = Some(cr_total);
                    record.size_text = format!("{:.1} MB", cr_total as f64 / 1_048_576.0);
                } else if status.as_u16() == 200 {
                    if let Some(cl) = response.content_length() {
                        total_bytes = Some(cl);
                        record.size_text = format!("{:.1} MB", cl as f64 / 1_048_576.0);
                    }
                }

                let mut stream = response.bytes_stream();
                let mut got_this_chunk: u64 = 0;

                while let Some(chunk_res) = stream.next().await {
                    if cancelled_set
                        .lock()
                        .ok()
                        .map(|s| s.contains(&id))
                        .unwrap_or(false)
                    {
                        let _ = tokio::fs::remove_file(&file_path).await;
                        return;
                    }

                    let mut was_paused = false;
                    while paused_map
                        .lock()
                        .ok()
                        .and_then(|m| m.get(&id).copied())
                        .unwrap_or(false)
                    {
                        if !was_paused {
                            was_paused = true;
                            record.status = "paused".to_string();
                            record.speed_text = "Paused".to_string();
                            let _ = db.upsert_download(&record);
                            notify_ui_handle(&ui_weak, &db);
                        }
                        tokio::time::sleep(Duration::from_millis(200)).await;
                    }
                    if was_paused {
                        record.status = "downloading".to_string();
                    }

                    match chunk_res {
                        Ok(chunk) => {
                            if file.write_all(&chunk).await.is_err() {
                                record.status = "failed".to_string();
                                record.speed_text = "Disk write error".to_string();
                                break;
                            }
                            got_this_chunk += chunk.len() as u64;
                            offset += chunk.len() as u64;

                            if last_ui_push.elapsed() >= Duration::from_millis(250) {
                                last_ui_push = Instant::now();
                                let elapsed_secs = started_at.elapsed().as_secs_f64().max(0.2);
                                let mb_s = (offset as f64 / 1_048_576.0) / elapsed_secs;
                                record.speed_text = format!("{mb_s:.1} MB/s");
                                if let Some(total) = total_bytes {
                                    if total > 0 {
                                        record.progress = (offset as f64 / total as f64).min(1.0);
                                        record.size_text =
                                            format!("{:.1} MB", total as f64 / 1_048_576.0);
                                    }
                                } else {
                                    record.size_text =
                                        format!("{:.1} MB", offset as f64 / 1_048_576.0);
                                }
                                let _ = db.upsert_download(&record);
                                notify_ui_handle(&ui_weak, &db);
                            }
                        }
                        Err(_) => {
                            record.status = "failed".to_string();
                            record.speed_text = "Connection interrupted".to_string();
                            break;
                        }
                    }
                }

                if record.status == "failed" || status.as_u16() == 200 || got_this_chunk == 0 {
                    break;
                }
            }

            let _ = file.flush().await;

            if record.status != "failed" && offset > 0 {
                record.status = "completed".to_string();
                record.progress = 1.0;
                record.speed_text = "Saved offline".to_string();
                record.size_text = format!("{:.1} MB", offset as f64 / 1_048_576.0);
            } else if record.status != "failed" {
                record.status = "failed".to_string();
                record.speed_text = "Downloaded 0 bytes".to_string();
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
        if let Ok(mut set) = self.cancelled_ids.lock() {
            set.insert(id.to_string());
        }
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
