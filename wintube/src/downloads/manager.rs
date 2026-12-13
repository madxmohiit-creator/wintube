use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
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

        let lower_pref = preferred_quality.to_lowercase();
        let wants_audio_only = lower_pref.contains("audio")
            || lower_pref.contains("m4a")
            || lower_pref.contains("opus")
            || lower_pref.contains("mp3");
        let ext = if wants_audio_only { "m4a" } else { "mp4" };
        let file_path = target_dir
            .join(format!("{video_id}.{ext}"))
            .to_string_lossy()
            .to_string();
        let companion_audio_path = target_dir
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
                preferred_quality.clone()
            },
            format: if wants_audio_only {
                "M4A".to_string()
            } else {
                "MP4".to_string()
            },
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

            let target_height: u32 = if lower_pref.contains("2160") || lower_pref.contains("4k") {
                2160
            } else if lower_pref.contains("1080") {
                1080
            } else if lower_pref.contains("720") {
                720
            } else if lower_pref.contains("480") {
                480
            } else if lower_pref.contains("360") {
                360
            } else {
                1080
            };

            // Pick a guaranteed native-playable stream (H.264 avc1 MP4 for video, M4A AAC for audio).
            // For adaptive video-only MP4 (480p/720p/1080p), also capture the companion AAC audio URL
            // so offline playback has crisp, synchronized audio + video!
            let (stream_url, companion_audio_url, resolved_quality, resolved_len): (
                String,
                Option<String>,
                String,
                Option<u64>,
            ) = if wants_audio_only {
                if let Some(track) = manifest.audio_tracks.first() {
                    (track.url.clone(), None, "Audio".to_string(), None)
                } else if let Some(f) = manifest
                    .formats
                    .iter()
                    .find(|f| f.url.is_some() && f.mime_type.contains("audio/"))
                {
                    (
                        f.url.clone().unwrap_or_default(),
                        None,
                        "Audio".to_string(),
                        f.content_length,
                    )
                } else {
                    record.status = "failed".to_string();
                    record.speed_text = "No downloadable audio stream".to_string();
                    let _ = db.upsert_download(&record);
                    notify_ui_handle(&ui_weak, &db);
                    return;
                }
            } else {
                let chosen_fmt = if target_height <= 360 {
                    manifest
                        .formats
                        .iter()
                        .find(|f| {
                            f.url.is_some()
                                && f.is_progressive
                                && f.mime_type.contains("video/mp4")
                                && f.codecs.contains("avc1")
                        })
                        .or_else(|| {
                            manifest
                                .formats
                                .iter()
                                .filter(|f| {
                                    f.url.is_some()
                                        && f.mime_type.contains("video/mp4")
                                        && f.codecs.contains("avc1")
                                })
                                .min_by_key(|f| {
                                    (f.height.unwrap_or(360) as i32 - target_height as i32)
                                        .unsigned_abs()
                                })
                        })
                } else {
                    // Strictly prefer H.264 (avc1) MP4 so native rusty_h264 playback ALWAYS works
                    // (even when 4K is requested and YouTube only serves VP9/AV1 at 2160p, this picks
                    // the highest available H.264 stream such as 1080p avc1 instead of an unplayable file).
                    manifest
                        .formats
                        .iter()
                        .filter(|f| {
                            f.url.is_some()
                                && f.mime_type.contains("video/mp4")
                                && f.codecs.contains("avc1")
                        })
                        .min_by_key(|f| {
                            (f.height.unwrap_or(720) as i32 - target_height as i32).unsigned_abs()
                        })
                        .or_else(|| {
                            manifest.formats.iter().find(|f| {
                                f.url.is_some()
                                    && f.is_progressive
                                    && f.mime_type.contains("video/mp4")
                            })
                        })
                }
                .or_else(|| {
                    manifest
                        .formats
                        .iter()
                        .find(|f| f.url.is_some() && f.mime_type.contains("video/mp4"))
                });

                let Some(fmt) = chosen_fmt else {
                    record.status = "failed".to_string();
                    record.speed_text = "No playable MP4 stream found".to_string();
                    let _ = db.upsert_download(&record);
                    notify_ui_handle(&ui_weak, &db);
                    return;
                };

                let Some(url) = fmt.url.clone() else {
                    record.status = "failed".to_string();
                    record.speed_text = "Stream URL unavailable".to_string();
                    let _ = db.upsert_download(&record);
                    notify_ui_handle(&ui_weak, &db);
                    return;
                };

                let needs_companion_audio = !fmt.is_progressive;
                let aud_url = if needs_companion_audio {
                    manifest.audio_tracks.first().map(|t| t.url.clone())
                } else {
                    None
                };
                (url, aud_url, fmt.quality_label.clone(), fmt.content_length)
            };

            record.quality = resolved_quality;
            let _ = db.upsert_download(&record);
            notify_ui_handle(&ui_weak, &db);

            // Clean any stale companion audio from an older download of the same video
            let _ = tokio::fs::remove_file(&companion_audio_path).await;

            // Download primary stream (progress 0.0 -> 0.88 if companion audio also needed, else 0.0 -> 1.0)
            let mut active_companion_audio = companion_audio_url;
            let primary_weight = if active_companion_audio.is_some() { 0.88 } else { 1.0 };
            let primary_res = download_stream_to_file(
                &client,
                &stream_url,
                &manifest.user_agent,
                &file_path,
                resolved_len,
                &id,
                &mut record,
                0.0,
                primary_weight,
                &db,
                &ui_weak,
                &paused_map,
                &cancelled_set,
            )
            .await;

            let primary_bytes = match primary_res {
                Ok(bytes) => bytes,
                Err(DownloadOutcome::Cancelled) => {
                    let _ = tokio::fs::remove_file(&file_path).await;
                    let _ = tokio::fs::remove_file(&companion_audio_path).await;
                    return;
                }
                Err(DownloadOutcome::Failed(msg)) => {
                    // If progressive MP4 returned HTTP 403, automatically fall back to adaptive H.264 MP4 + companion AAC audio
                    let fallback_adaptive = if !wants_audio_only && active_companion_audio.is_none() {
                        manifest
                            .formats
                            .iter()
                            .filter(|f| {
                                !f.is_progressive
                                    && f.url.is_some()
                                    && f.mime_type.contains("video/mp4")
                                    && f.codecs.contains("avc1")
                            })
                            .min_by_key(|f| {
                                (f.height.unwrap_or(480) as i32 - target_height as i32)
                                    .unsigned_abs()
                            })
                    } else {
                        None
                    };

                    if let Some(alt_fmt) = fallback_adaptive {
                        if let Some(alt_url) = alt_fmt.url.clone() {
                            record.quality = alt_fmt.quality_label.clone();
                            record.speed_text = "Switching to adaptive MP4...".to_string();
                            let _ = db.upsert_download(&record);
                            notify_ui_handle(&ui_weak, &db);
                            active_companion_audio =
                                manifest.audio_tracks.first().map(|t| t.url.clone());
                            match download_stream_to_file(
                                &client,
                                &alt_url,
                                &manifest.user_agent,
                                &file_path,
                                alt_fmt.content_length,
                                &id,
                                &mut record,
                                0.0,
                                0.88,
                                &db,
                                &ui_weak,
                                &paused_map,
                                &cancelled_set,
                            )
                            .await
                            {
                                Ok(bytes) => bytes,
                                Err(DownloadOutcome::Cancelled) => {
                                    let _ = tokio::fs::remove_file(&file_path).await;
                                    let _ = tokio::fs::remove_file(&companion_audio_path).await;
                                    return;
                                }
                                Err(DownloadOutcome::Failed(msg2)) => {
                                    let _ = tokio::fs::remove_file(&file_path).await;
                                    record.status = "failed".to_string();
                                    record.speed_text = msg2;
                                    let _ = db.upsert_download(&record);
                                    notify_ui_handle(&ui_weak, &db);
                                    return;
                                }
                            }
                        } else {
                            let _ = tokio::fs::remove_file(&file_path).await;
                            record.status = "failed".to_string();
                            record.speed_text = msg;
                            let _ = db.upsert_download(&record);
                            notify_ui_handle(&ui_weak, &db);
                            return;
                        }
                    } else {
                        let _ = tokio::fs::remove_file(&file_path).await;
                        record.status = "failed".to_string();
                        record.speed_text = msg;
                        let _ = db.upsert_download(&record);
                        notify_ui_handle(&ui_weak, &db);
                        return;
                    }
                }
            };

            let mut total_saved_bytes = primary_bytes;

            // Download companion AAC audio stream for adaptive MP4 videos
            if let Some(aud_url) = active_companion_audio {
                record.speed_text = "Saving audio track...".to_string();
                let _ = db.upsert_download(&record);
                notify_ui_handle(&ui_weak, &db);

                match download_stream_to_file(
                    &client,
                    &aud_url,
                    &manifest.user_agent,
                    &companion_audio_path,
                    None,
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
                    Ok(aud_bytes) => {
                        total_saved_bytes += aud_bytes;
                    }
                    Err(DownloadOutcome::Cancelled) => {
                        let _ = tokio::fs::remove_file(&file_path).await;
                        let _ = tokio::fs::remove_file(&companion_audio_path).await;
                        return;
                    }
                    Err(DownloadOutcome::Failed(_)) => {
                        // Video still succeeded; remove partial audio so player doesn't fail on corrupt audio
                        let _ = tokio::fs::remove_file(&companion_audio_path).await;
                    }
                }
            }

            if total_saved_bytes > 0 {
                record.status = "completed".to_string();
                record.progress = 1.0;
                record.speed_text = "Saved offline".to_string();
                record.size_text = format!("{:.1} MB", total_saved_bytes as f64 / 1_048_576.0);
            } else {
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
        if let Ok(list) = self.db.list_downloads() {
            if let Some(item) = list.iter().find(|d| d.id == id) {
                let p = Path::new(&item.file_path);
                let _ = std::fs::remove_file(p);
                if let Some(companion) = companion_audio_path_for(&item.file_path) {
                    let _ = std::fs::remove_file(companion);
                }
            }
        }
        let _ = self.db.remove_download(id);
        self.notify_ui();
    }

    fn notify_ui(&self) {
        notify_ui_handle(&self.ui_weak, &self.db);
    }
}

pub fn companion_audio_path_for(video_file_path: &str) -> Option<String> {
    let p = Path::new(video_file_path);
    let stem = p.file_stem()?.to_str()?;
    let parent = p.parent()?;
    Some(
        parent
            .join(format!("{stem}.audio.m4a"))
            .to_string_lossy()
            .to_string(),
    )
}

enum DownloadOutcome {
    Cancelled,
    Failed(String),
}

#[allow(clippy::too_many_arguments)]
async fn download_stream_to_file(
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
        .map_err(|_| DownloadOutcome::Failed("Cannot write to Videos\\WinTube".to_string()))?;

    // Use YouTube's native `&range=` chunks on googlevideo.com (bypasses plain-GET adaptive
    // throttling and HTTP 403s, runs at full wire speed, resumes cleanly on TCP drop).
    const CHUNK_SIZE: u64 = 4_194_304;
    let is_googlevideo = stream_url.contains("googlevideo.com");
    let mut offset: u64 = 0;
    let mut total_bytes: Option<u64> = known_len;
    let mut last_ui_push = Instant::now();
    let started_at = Instant::now();
    let mut retries: u32 = 0;
    let mut prefer_plain = !is_googlevideo;

    loop {
        if cancelled_set
            .lock()
            .ok()
            .map(|s| s.contains(id))
            .unwrap_or(false)
        {
            return Err(DownloadOutcome::Cancelled);
        }

        if let Some(total) = total_bytes {
            if offset >= total && total > 0 {
                break;
            }
        }

        let using_plain_get = prefer_plain && offset == 0;
        let expected_chunk_len: Option<u64> = if using_plain_get {
            None
        } else {
            let end = match total_bytes {
                Some(total) if total > 0 => (offset + CHUNK_SIZE - 1).min(total - 1),
                _ => offset + CHUNK_SIZE - 1,
            };
            Some(end - offset + 1)
        };

        let req = if using_plain_get {
            client
                .http_client()
                .get(stream_url)
                .header("User-Agent", user_agent)
                .timeout(Duration::from_secs(180))
        } else if is_googlevideo {
            let end = offset + expected_chunk_len.unwrap_or(CHUNK_SIZE) - 1;
            let sep = if stream_url.contains('?') { '&' } else { '?' };
            let chunk_url = format!("{stream_url}{sep}range={offset}-{end}");
            client
                .http_client()
                .get(&chunk_url)
                .header("User-Agent", user_agent)
                .timeout(Duration::from_secs(90))
        } else {
            let end = offset + expected_chunk_len.unwrap_or(CHUNK_SIZE) - 1;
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
                    return Err(DownloadOutcome::Failed(
                        "Network error while downloading".to_string(),
                    ));
                }
                tokio::time::sleep(Duration::from_millis(300)).await;
                continue;
            }
        };

        let status = response.status();
        if !status.is_success() && status.as_u16() != 206 {
            if offset == 0 && is_googlevideo && !prefer_plain {
                prefer_plain = true;
                continue;
            }
            return Err(DownloadOutcome::Failed(format!(
                "Stream rejected (HTTP {})",
                status.as_u16()
            )));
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
        } else if using_plain_get {
            if let Some(cl) = response.content_length() {
                if cl > 0 {
                    total_bytes = Some(cl);
                    record.size_text = format!("{:.1} MB", cl as f64 / 1_048_576.0);
                }
            }
        }

        let mut stream = response.bytes_stream();
        let mut got_this_req: u64 = 0;
        let mut stream_err = false;

        while let Some(chunk_res) = stream.next().await {
            if cancelled_set
                .lock()
                .ok()
                .map(|s| s.contains(id))
                .unwrap_or(false)
            {
                return Err(DownloadOutcome::Cancelled);
            }

            let mut was_paused = false;
            while paused_map
                .lock()
                .ok()
                .and_then(|m| m.get(id).copied())
                .unwrap_or(false)
            {
                if !was_paused {
                    was_paused = true;
                    record.status = "paused".to_string();
                    record.speed_text = "Paused".to_string();
                    let _ = db.upsert_download(record);
                    notify_ui_handle(ui_weak, db);
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            if was_paused {
                record.status = "downloading".to_string();
            }

            match chunk_res {
                Ok(chunk) => {
                    if file.write_all(&chunk).await.is_err() {
                        return Err(DownloadOutcome::Failed("Disk write error".to_string()));
                    }
                    got_this_req += chunk.len() as u64;
                    offset += chunk.len() as u64;

                    if last_ui_push.elapsed() >= Duration::from_millis(250) {
                        last_ui_push = Instant::now();
                        let elapsed_secs = started_at.elapsed().as_secs_f64().max(0.2);
                        let mb_s = (offset as f64 / 1_048_576.0) / elapsed_secs;
                        record.speed_text = format!("{mb_s:.1} MB/s");
                        if let Some(total) = total_bytes {
                            if total > 0 {
                                let frac = (offset as f64 / total as f64).min(1.0);
                                record.progress = (progress_base + frac * progress_weight).min(0.99);
                                record.size_text =
                                    format!("{:.1} MB", total as f64 / 1_048_576.0);
                            }
                        } else {
                            record.size_text = format!("{:.1} MB", offset as f64 / 1_048_576.0);
                        }
                        let _ = db.upsert_download(record);
                        notify_ui_handle(ui_weak, db);
                    }
                }
                Err(_) => {
                    stream_err = true;
                    retries += 1;
                    if retries >= 5 {
                        return Err(DownloadOutcome::Failed(
                            "Connection interrupted".to_string(),
                        ));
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
        } else if using_plain_get && !stream_err {
            break;
        } else if !stream_err {
            if let Some(exp) = expected_chunk_len {
                if got_this_req < exp {
                    break;
                }
            }
        }
    }

    let _ = file.flush().await;
    Ok(offset)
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
