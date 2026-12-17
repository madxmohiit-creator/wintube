use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures_util::StreamExt;
use parking_lot::Mutex;
use slint::Weak;
use tokio::fs::OpenOptions;
use tokio::io::AsyncWriteExt;
use tokio::runtime::Runtime;

use crate::config::theme::ThemeSettings;
use crate::innertube::client::InnerTubeClient;
use crate::innertube::models::{PlayerManifest, VideoMetadata};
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

    pub fn enqueue(
        &self,
        video_id: String,
        metadata: Option<VideoMetadata>,
        preferred_quality: String,
    ) {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let id = format!("dl-{nanos}");

        let configured = ThemeSettings::load(&self.db)
            .unwrap_or_default()
            .download_dir;
        let trimmed = configured.trim();
        let target_dir = if !trimmed.is_empty() {
            PathBuf::from(trimmed)
        } else {
            PathBuf::from(crate::config::theme::default_download_dir())
        };
        let _ = std::fs::create_dir_all(&target_dir);

        let title = metadata
            .as_ref()
            .map(|m| m.title.clone())
            .unwrap_or_else(|| video_id.clone());
        let channel = metadata
            .as_ref()
            .map(|m| m.channel.clone())
            .unwrap_or_else(|| "YouTube".to_string());

        let lower_pref = preferred_quality.to_lowercase();
        let wants_audio = lower_pref.contains("audio")
            || lower_pref.contains("m4a")
            || lower_pref.contains("mp3");
        let ext = if wants_audio { "m4a" } else { "mp4" };
        let file_path = target_dir
            .join(format!("{video_id}.{ext}"))
            .to_string_lossy()
            .to_string();
        let companion_path = target_dir
            .join(format!("{video_id}.audio.m4a"))
            .to_string_lossy()
            .to_string();

        let mut record = StoredDownload {
            id: id.clone(),
            video_id: video_id.clone(),
            title,
            channel,
            quality: if preferred_quality.is_empty() {
                "1080p".to_string()
            } else {
                preferred_quality
            },
            format: if wants_audio { "M4A" } else { "MP4" }.to_string(),
            status: "downloading".to_string(),
            progress: 0.0,
            speed_text: "Resolving stream...".to_string(),
            size_text: "—".to_string(),
            file_path: file_path.clone(),
        };

        let _ = self.db.upsert_download(&record);
        notify_ui(&self.ui_weak, &self.db);

        let db = self.db.clone();
        let client = self.client.clone();
        let ui_weak = self.ui_weak.clone();
        let paused_map = self.paused_ids.clone();
        let cancelled_set = self.cancelled_ids.clone();

        self.rt.spawn(async move {
            let target_height = parse_target_height(&lower_pref);
            let _ = tokio::fs::remove_file(&companion_path).await;

            let mut tried_clients: Vec<String> = Vec::new();
            let mut last_error = "Could not resolve YouTube stream".to_string();

            // Rotate through up to 3 InnerTube clients if googlevideo rejects a download with HTTP 403
            for attempt in 0..3 {
                let manifest = match client
                    .fetch_player_excluding(&video_id, &tried_clients)
                    .await
                {
                    Ok(m) => m,
                    Err(_) => break,
                };
                tried_clients.push(manifest.client_used.clone());

                let Some(plan) = select_download_plan(&manifest, wants_audio, target_height) else {
                    last_error = "No playable MP4/M4A stream found".to_string();
                    continue;
                };

                record.quality = plan.quality_label;
                if attempt > 0 {
                    record.speed_text = "Switching stream client...".to_string();
                }
                let _ = db.upsert_download(&record);
                notify_ui(&ui_weak, &db);

                let primary_weight = if plan.companion_audio_url.is_some() {
                    0.88
                } else {
                    1.0
                };

                match download_to_file(
                    &client,
                    &plan.primary_url,
                    &manifest.user_agent,
                    &file_path,
                    plan.primary_len,
                    &id,
                    &mut record,
                    0.0,
                    primary_weight,
                    &db,
                    &ui_weak,
                    &paused_map,
                    &cancelled_set,
                )
                .await
                {
                    Ok(primary_bytes) => {
                        let mut total_bytes = primary_bytes;

                        if let Some(aud_url) = plan.companion_audio_url {
                            record.speed_text = "Saving audio track...".to_string();
                            let _ = db.upsert_download(&record);
                            notify_ui(&ui_weak, &db);

                            match download_to_file(
                                &client,
                                &aud_url,
                                &manifest.user_agent,
                                &companion_path,
                                plan.companion_audio_len,
                                &id,
                                &mut record,
                                0.88,
                                0.12,
                                &db,
                                &ui_weak,
                                &paused_map,
                                &cancelled_set,
                            )
                            .await
                            {
                                Ok(aud_bytes) => total_bytes += aud_bytes,
                                Err(DownloadOutcome::Cancelled) => {
                                    let _ = tokio::fs::remove_file(&file_path).await;
                                    let _ = tokio::fs::remove_file(&companion_path).await;
                                    return;
                                }
                                Err(DownloadOutcome::Failed { .. }) => {
                                    let _ = tokio::fs::remove_file(&companion_path).await;
                                }
                            }
                        }

                        if total_bytes > 0 {
                            record.status = "completed".to_string();
                            record.progress = 1.0;
                            record.speed_text = "Saved offline".to_string();
                            record.size_text =
                                format!("{:.1} MB", total_bytes as f64 / 1_048_576.0);
                        } else {
                            record.status = "failed".to_string();
                            record.speed_text = "Downloaded 0 bytes".to_string();
                        }
                        let _ = db.upsert_download(&record);
                        notify_ui(&ui_weak, &db);
                        if total_bytes > 0 {
                            if let Ok((stats, unlock_msg)) = db.record_download_completed() {
                                let ui_done = ui_weak.clone();
                                let unlocked_str = unlock_msg.map(|m| m.to_string());
                                let dl_title = record.title.clone();
                                let dl_count = stats.downloads_completed as i32;
                                let sakura = stats.is_sakura_unlocked();
                                let rt_c = tokio::runtime::Handle::current();
                                let _ = slint::invoke_from_event_loop(move || {
                                    if let Some(app) = ui_done.upgrade() {
                                        app.set_downloads_completed(dl_count);
                                        app.set_sakura_unlocked(sakura);
                                        if app.get_chime_enabled() {
                                            crate::player::audio::play_ui_chime(
                                                if unlocked_str.is_some() { 2 } else { 1 },
                                            );
                                        }
                                        let msg = unlocked_str.unwrap_or_else(|| {
                                            format!("Saved offline: {dl_title}")
                                        });
                                        crate::show_celebration(&rt_c, &ui_done, msg);
                                    }
                                });
                            }
                        }
                        return;
                    }
                    Err(DownloadOutcome::Cancelled) => {
                        let _ = tokio::fs::remove_file(&file_path).await;
                        let _ = tokio::fs::remove_file(&companion_path).await;
                        return;
                    }
                    Err(DownloadOutcome::Failed { msg, retry_client }) => {
                        let _ = tokio::fs::remove_file(&file_path).await;
                        last_error = msg;
                        if !retry_client {
                            break;
                        }
                    }
                }
            }

            record.status = "failed".to_string();
            record.speed_text = last_error;
            let _ = db.upsert_download(&record);
            notify_ui(&ui_weak, &db);
        });
    }

    pub fn toggle_pause(&self, id: &str) {
        let mut map = self.paused_ids.lock();
        let entry = map.entry(id.to_string()).or_insert(false);
        *entry = !*entry;
        drop(map);
        notify_ui(&self.ui_weak, &self.db);
    }

    pub fn remove(&self, id: &str) {
        self.cancelled_ids.lock().insert(id.to_string());
        if let Ok(list) = self.db.list_downloads() {
            if let Some(item) = list.iter().find(|d| d.id == id) {
                let _ = std::fs::remove_file(&item.file_path);
                if let Some(comp) = companion_audio_path_for(&item.file_path) {
                    let _ = std::fs::remove_file(comp);
                }
            }
        }
        let _ = self.db.remove_download(id);
        notify_ui(&self.ui_weak, &self.db);
    }
}

pub fn companion_audio_path_for(video_file_path: &str) -> Option<String> {
    let p = Path::new(video_file_path);
    let stem = p.file_stem()?.to_str()?;
    Some(
        p.parent()?
            .join(format!("{stem}.audio.m4a"))
            .to_string_lossy()
            .to_string(),
    )
}

pub fn open_in_explorer(path: &str) {
    #[cfg(target_os = "windows")]
    {
        let trimmed = path.trim();
        if trimmed.is_empty() {
            return;
        }
        let p = Path::new(trimmed);
        if p.is_dir() {
            let _ = std::process::Command::new("explorer.exe").arg(p).spawn();
        } else if p.exists() {
            let _ = std::process::Command::new("explorer.exe")
                .arg(format!("/select,{}", p.display()))
                .spawn();
        } else if let Some(parent) = p.parent() {
            let _ = std::fs::create_dir_all(parent);
            let _ = std::process::Command::new("explorer.exe")
                .arg(parent)
                .spawn();
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = path;
    }
}

struct DownloadPlan {
    primary_url: String,
    primary_len: Option<u64>,
    companion_audio_url: Option<String>,
    companion_audio_len: Option<u64>,
    quality_label: String,
}

fn parse_target_height(pref: &str) -> u32 {
    if pref.contains("2160") || pref.contains("4k") {
        2160
    } else if pref.contains("1080") {
        1080
    } else if pref.contains("720") {
        720
    } else if pref.contains("480") {
        480
    } else if pref.contains("360") {
        360
    } else {
        1080
    }
}

fn select_download_plan(
    manifest: &PlayerManifest,
    wants_audio: bool,
    target_height: u32,
) -> Option<DownloadPlan> {
    if wants_audio {
        if let Some(track) = manifest.audio_tracks.first() {
            return Some(DownloadPlan {
                primary_url: track.url.clone(),
                primary_len: track.content_length,
                companion_audio_url: None,
                companion_audio_len: None,
                quality_label: "Audio".to_string(),
            });
        }
        let fmt = manifest
            .formats
            .iter()
            .find(|f| f.url.is_some() && f.mime_type.contains("audio/"))?;
        return Some(DownloadPlan {
            primary_url: fmt.url.clone()?,
            primary_len: fmt.content_length,
            companion_audio_url: None,
            companion_audio_len: None,
            quality_label: "Audio".to_string(),
        });
    }

    let chosen = if target_height <= 360 {
        manifest
            .formats
            .iter()
            .find(|f| {
                f.url.is_some()
                    && f.is_progressive
                    && f.mime_type.contains("video/mp4")
                    && f.codecs.contains("avc1")
            })
            .or_else(|| closest_h264_mp4(manifest, target_height))
    } else {
        closest_h264_mp4(manifest, target_height).or_else(|| {
            manifest
                .formats
                .iter()
                .find(|f| f.url.is_some() && f.mime_type.contains("video/mp4"))
        })
    }?;

    let (aud_url, aud_len) = if !chosen.is_progressive {
        manifest
            .audio_tracks
            .first()
            .map(|t| (Some(t.url.clone()), t.content_length))
            .unwrap_or((None, None))
    } else {
        (None, None)
    };

    Some(DownloadPlan {
        primary_url: chosen.url.clone()?,
        primary_len: chosen.content_length,
        companion_audio_url: aud_url,
        companion_audio_len: aud_len,
        quality_label: chosen.quality_label.clone(),
    })
}

fn closest_h264_mp4(
    manifest: &PlayerManifest,
    target_height: u32,
) -> Option<&crate::innertube::models::StreamFormat> {
    manifest
        .formats
        .iter()
        .filter(|f| {
            f.url.is_some() && f.mime_type.contains("video/mp4") && f.codecs.contains("avc1")
        })
        .min_by_key(|f| (f.height.unwrap_or(720) as i32 - target_height as i32).unsigned_abs())
}

enum DownloadOutcome {
    Cancelled,
    Failed { msg: String, retry_client: bool },
}

#[allow(clippy::too_many_arguments)]
async fn download_to_file(
    client: &Arc<InnerTubeClient>,
    stream_url: &str,
    user_agent: &str,
    dest_path: &str,
    known_len: Option<u64>,
    id: &str,
    record: &mut StoredDownload,
    progress_base: f64,
    progress_weight: f64,
    db: &Arc<Database>,
    ui_weak: &Weak<AppWindow>,
    paused_map: &Arc<Mutex<HashMap<String, bool>>>,
    cancelled_set: &Arc<Mutex<HashSet<String>>>,
) -> Result<u64, DownloadOutcome> {
    let mut file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(dest_path)
        .await
        .map_err(|_| DownloadOutcome::Failed {
            msg: "Cannot write to download folder".to_string(),
            retry_client: false,
        })?;

    const CHUNK_SIZE: u64 = 4_194_304;
    let is_googlevideo = stream_url.contains("googlevideo.com");
    let mut offset: u64 = 0;
    let mut total_bytes = known_len;
    let mut last_ui_push = Instant::now();
    let started_at = Instant::now();
    let mut retries = 0u32;

    loop {
        if cancelled_set.lock().contains(id) {
            return Err(DownloadOutcome::Cancelled);
        }
        if let Some(total) = total_bytes {
            if total > 0 && offset >= total {
                break;
            }
        }

        let end = match total_bytes {
            Some(total) if total > 0 => (offset + CHUNK_SIZE - 1).min(total - 1),
            _ => offset + CHUNK_SIZE - 1,
        };
        let expected_len = end - offset + 1;

        let req = if is_googlevideo {
            let sep = if stream_url.contains('?') { '&' } else { '?' };
            client
                .http_client()
                .get(format!("{stream_url}{sep}range={offset}-{end}"))
                .header("User-Agent", user_agent)
                .timeout(Duration::from_secs(90))
        } else {
            client
                .http_client()
                .get(stream_url)
                .header("User-Agent", user_agent)
                .header("Range", format!("bytes={offset}-{end}"))
                .timeout(Duration::from_secs(90))
        };

        let response = match req.send().await {
            Ok(r) => r,
            Err(_) => {
                retries += 1;
                if retries >= 4 {
                    return Err(DownloadOutcome::Failed {
                        msg: "Network error while downloading".to_string(),
                        retry_client: false,
                    });
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
                continue;
            }
        };

        let status = response.status().as_u16();
        if status == 403 || status == 410 {
            return Err(DownloadOutcome::Failed {
                msg: format!("Stream rejected (HTTP {status})"),
                retry_client: true,
            });
        }
        if !(200..300).contains(&status) {
            return Err(DownloadOutcome::Failed {
                msg: format!("Download HTTP {status}"),
                retry_client: false,
            });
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
        }

        let mut stream = response.bytes_stream();
        let mut got_this_req: u64 = 0;
        let mut stream_err = false;

        while let Some(chunk_res) = stream.next().await {
            if cancelled_set.lock().contains(id) {
                return Err(DownloadOutcome::Cancelled);
            }

            let mut was_paused = false;
            loop {
                let is_paused = paused_map.lock().get(id).copied().unwrap_or(false);
                if !is_paused {
                    break;
                }
                if !was_paused {
                    was_paused = true;
                    record.status = "paused".to_string();
                    record.speed_text = "Paused".to_string();
                    let _ = db.upsert_download(record);
                    notify_ui(ui_weak, db);
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            if was_paused {
                record.status = "downloading".to_string();
            }

            match chunk_res {
                Ok(chunk) => {
                    if file.write_all(&chunk).await.is_err() {
                        return Err(DownloadOutcome::Failed {
                            msg: "Disk write error".to_string(),
                            retry_client: false,
                        });
                    }
                    got_this_req += chunk.len() as u64;
                    offset += chunk.len() as u64;

                    if last_ui_push.elapsed() >= Duration::from_millis(250) {
                        last_ui_push = Instant::now();
                        let secs = started_at.elapsed().as_secs_f64().max(0.2);
                        record.speed_text =
                            format!("{:.1} MB/s", (offset as f64 / 1_048_576.0) / secs);
                        if let Some(total) = total_bytes.filter(|&t| t > 0) {
                            let frac = (offset as f64 / total as f64).min(1.0);
                            record.progress = (progress_base + frac * progress_weight).min(0.99);
                            record.size_text = format!("{:.1} MB", total as f64 / 1_048_576.0);
                        } else {
                            record.size_text = format!("{:.1} MB", offset as f64 / 1_048_576.0);
                        }
                        let _ = db.upsert_download(record);
                        notify_ui(ui_weak, db);
                    }
                }
                Err(_) => {
                    stream_err = true;
                    retries += 1;
                    if retries >= 5 {
                        return Err(DownloadOutcome::Failed {
                            msg: "Connection interrupted".to_string(),
                            retry_client: false,
                        });
                    }
                    break;
                }
            }
        }

        if got_this_req == 0 {
            break;
        }
        if let Some(total) = total_bytes {
            if offset >= total {
                break;
            }
        } else if !stream_err && got_this_req < expected_len {
            break;
        }
    }

    let _ = file.flush().await;
    Ok(offset)
}

fn notify_ui(ui_weak: &Weak<AppWindow>, db: &Arc<Database>) {
    let ui_c = ui_weak.clone();
    let db_c = db.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(app) = ui_c.upgrade() {
            refresh_downloads_ui(&app, &db_c);
        }
    });
}
