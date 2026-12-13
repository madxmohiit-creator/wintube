use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{anyhow, Result};
use reqwest::Client;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::runtime::Runtime;
use tokio::sync::Mutex as AsyncMutex;

use crate::innertube::client::InnerTubeClient;

const BLOCK_SIZE: u64 = 1_048_576; // 1 MB aligned cache blocks
const MAX_CACHED_BLOCKS: usize = 24; // 24 MB RAM ring per active stream

#[derive(Debug, Clone)]
pub enum StreamKind {
    Video {
        target_itag: u32,
        target_height: u32,
    },
    Audio,
}

#[derive(Debug, Clone)]
pub struct ProxyStreamSpec {
    pub url: String,
    pub content_length: Option<u64>,
    pub user_agent: String,
    pub content_type: String,
    pub video_id: Option<String>,
    pub client_used: Option<String>,
    pub kind: StreamKind,
}

struct UpstreamState {
    url: String,
    user_agent: String,
    total_len: Option<u64>,
    client_used: String,
    tried_clients: Vec<String>,
    reset_count: u32,
}

struct BlockCache {
    blocks: HashMap<u64, Arc<Vec<u8>>>,
    order: VecDeque<u64>,
}

impl BlockCache {
    fn new() -> Self {
        Self {
            blocks: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    fn get(&self, idx: u64) -> Option<Arc<Vec<u8>>> {
        self.blocks.get(&idx).cloned()
    }

    fn insert(&mut self, idx: u64, data: Arc<Vec<u8>>) {
        if self.blocks.contains_key(&idx) {
            self.blocks.insert(idx, data);
            return;
        }
        while self.order.len() >= MAX_CACHED_BLOCKS {
            if let Some(evict) = self.order.pop_front() {
                self.blocks.remove(&evict);
            }
        }
        self.order.push_back(idx);
        self.blocks.insert(idx, data);
    }

    fn clear(&mut self) {
        self.blocks.clear();
        self.order.clear();
    }
}

struct RegisteredStream {
    upstream: Mutex<UpstreamState>,
    cache: Mutex<BlockCache>,
    in_flight: Mutex<HashMap<u64, Arc<AsyncMutex<()>>>>,
    heal_lock: AsyncMutex<()>,
    content_type: String,
    video_id: Option<String>,
    kind: StreamKind,
    http: Client,
    innertube: Arc<InnerTubeClient>,
}

impl RegisteredStream {
    fn snapshot_upstream(&self) -> (String, String, Option<u64>) {
        let g = self.upstream.lock().unwrap();
        (g.url.clone(), g.user_agent.clone(), g.total_len)
    }

    fn set_total_len(&self, total: u64) {
        if total > 0 {
            if let Ok(mut g) = self.upstream.lock() {
                g.total_len = Some(total);
            }
        }
    }

    /// Probes byte 0..1 when Content-Length wasn't supplied by YouTube's manifest.
    async fn ensure_total_len(&self) -> Option<u64> {
        let (url, ua, existing) = self.snapshot_upstream();
        if existing.filter(|&l| l > 0).is_some() {
            return existing;
        }
        if let Ok(resp) = send_upstream_range(&self.http, &url, &ua, 0, 1).await {
            if let Some(total) = parse_content_range_total_hdr(&resp) {
                self.set_total_len(total);
                return Some(total);
            }
            if let Some(cl) = resp.content_length() {
                if cl > 2 {
                    self.set_total_len(cl);
                    return Some(cl);
                }
            }
        }
        None
    }

    /// Transparently rotates to the next working YouTube InnerTube client when `googlevideo.com`
    /// returns HTTP 403/410 mid-stream or after seeking — Media Foundation never sees an error.
    async fn heal_on_403(&self, failed_url: &str) -> bool {
        let Some(video_id) = self.video_id.clone() else {
            return false;
        };

        let _guard = self.heal_lock.lock().await;

        // If another concurrent request already rotated away from `failed_url`, reuse the new URL!
        let (current_url, exclude_list) = {
            let mut g = self.upstream.lock().unwrap();
            if g.url != failed_url {
                return true;
            }
            if !g.client_used.is_empty()
                && !g
                    .tried_clients
                    .iter()
                    .any(|c| c.eq_ignore_ascii_case(&g.client_used))
            {
                let failed_client = g.client_used.clone();
                g.tried_clients.push(failed_client);
            }
            if g.tried_clients.len() >= 5 {
                if g.reset_count >= 1 {
                    return false;
                }
                g.tried_clients.clear();
                g.reset_count += 1;
            }
            (g.url.clone(), g.tried_clients.clone())
        };
        let _ = current_url;

        let manifest = match self
            .innertube
            .fetch_player_excluding(&video_id, &exclude_list)
            .await
        {
            Ok(m) => m,
            Err(_) => {
                // Retry once without exclusions in case tokens simply expired
                match self.innertube.fetch_player(&video_id).await {
                    Ok(m) => m,
                    Err(_) => return false,
                }
            }
        };

        let replacement: Option<(String, Option<u64>)> = match &self.kind {
            StreamKind::Video {
                target_itag,
                target_height,
            } => {
                let exact = manifest
                    .formats
                    .iter()
                    .find(|f| f.itag == *target_itag && f.url.is_some());
                let closest_h264 = manifest
                    .formats
                    .iter()
                    .filter(|f| {
                        f.url.is_some()
                            && f.mime_type.contains("video/mp4")
                            && f.codecs.contains("avc1")
                    })
                    .min_by_key(|f| {
                        let h = f.height.unwrap_or(480) as i32;
                        (h - (*target_height as i32)).unsigned_abs()
                    });
                let any_mp4 = manifest
                    .formats
                    .iter()
                    .find(|f| f.url.is_some() && f.mime_type.contains("video/mp4"));

                exact
                    .or(closest_h264)
                    .or(any_mp4)
                    .and_then(|f| Some((f.url.clone()?, f.content_length)))
            }
            StreamKind::Audio => manifest
                .audio_tracks
                .first()
                .map(|t| (t.url.clone(), t.content_length)),
        };

        let Some((new_url, new_len)) = replacement else {
            return false;
        };

        let old_len = {
            let mut g = self.upstream.lock().unwrap();
            let prev_len = g.total_len;
            g.url = new_url;
            g.user_agent = manifest.user_agent;
            g.client_used = manifest.client_used;
            if let Some(nl) = new_len {
                if nl > 0 {
                    g.total_len = Some(nl);
                }
            }
            prev_len
        };

        // If the replacement format has a different byte length, clear stale cached blocks
        if old_len != new_len {
            if let Ok(mut c) = self.cache.lock() {
                c.clear();
            }
        }

        true
    }

    /// Fetches a 1 MB aligned block from RAM cache or upstream (with automatic 403 self-healing).
    async fn get_block(self: &Arc<Self>, block_idx: u64) -> Result<Arc<Vec<u8>>> {
        if let Some(hit) = self.cache.lock().unwrap().get(block_idx) {
            return Ok(hit);
        }

        // Deduplicate concurrent fetches for the exact same block
        let block_lock = {
            let mut map = self.in_flight.lock().unwrap();
            map.entry(block_idx)
                .or_insert_with(|| Arc::new(AsyncMutex::new(())))
                .clone()
        };
        let _blk_guard = block_lock.lock().await;

        if let Some(hit) = self.cache.lock().unwrap().get(block_idx) {
            return Ok(hit);
        }

        let start = block_idx * BLOCK_SIZE;
        let mut attempts = 0u32;

        loop {
            attempts += 1;
            let (url, ua, total_opt) = self.snapshot_upstream();
            if let Some(total) = total_opt {
                if start >= total {
                    return Ok(Arc::new(Vec::new()));
                }
            }

            let end = match total_opt {
                Some(total) if total > 0 => (start + BLOCK_SIZE - 1).min(total - 1),
                _ => start + BLOCK_SIZE - 1,
            };

            let resp = match send_upstream_range(&self.http, &url, &ua, start, end).await {
                Ok(r) => r,
                Err(err) => {
                    if attempts >= 4 {
                        return Err(anyhow!("Upstream network error: {err}"));
                    }
                    tokio::time::sleep(Duration::from_millis(180)).await;
                    continue;
                }
            };

            let status = resp.status().as_u16();
            if status == 403 || status == 410 || status == 404 {
                if attempts <= 4 && self.heal_on_403(&url).await {
                    continue;
                }
                return Err(anyhow!("Upstream rejected stream (HTTP {status})"));
            }

            if !(200..300).contains(&status) {
                if attempts >= 3 {
                    return Err(anyhow!("Upstream HTTP {status}"));
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue;
            }

            if let Some(total) = parse_content_range_total_hdr(&resp) {
                self.set_total_len(total);
            }

            let bytes = match resp.bytes().await {
                Ok(b) => b.to_vec(),
                Err(err) => {
                    if attempts >= 4 {
                        return Err(anyhow!("Upstream body read error: {err}"));
                    }
                    tokio::time::sleep(Duration::from_millis(150)).await;
                    continue;
                }
            };

            let expected = (end - start + 1) as usize;
            if bytes.len() < expected && total_opt.is_none() {
                self.set_total_len(start + bytes.len() as u64);
            }

            let arc = Arc::new(bytes);
            if !arc.is_empty() {
                self.cache.lock().unwrap().insert(block_idx, arc.clone());
            }

            // Cleanup in-flight entry
            if let Ok(mut map) = self.in_flight.lock() {
                map.remove(&block_idx);
            }

            return Ok(arc);
        }
    }

    fn prefetch_next(self: &Arc<Self>, next_block: u64) {
        let (_, _, total_opt) = self.snapshot_upstream();
        if let Some(total) = total_opt {
            if next_block * BLOCK_SIZE >= total {
                return;
            }
        }
        if self.cache.lock().unwrap().get(next_block).is_some() {
            return;
        }
        let this = self.clone();
        tokio::spawn(async move {
            let _ = this.get_block(next_block).await;
        });
    }
}

/// In-process `127.0.0.1` HTTP/1.1 media proxy for Windows Media Foundation (`IMFSourceReader`):
/// - Serves full `Accept-Ranges: bytes` / `206 Partial Content` with 1 MB RAM prefetch cache
/// - Translates HTTP `Range:` into YouTube's native `&range=` query parameter
/// - Automatically heals HTTP 403 mid-stream or on seek by rotating InnerTube clients transparently
pub struct LocalMediaProxy {
    port: u16,
    streams: Arc<Mutex<HashMap<u64, Arc<RegisteredStream>>>>,
    next_id: AtomicU64,
    http: Client,
    innertube: Arc<InnerTubeClient>,
}

impl LocalMediaProxy {
    pub fn start(rt: &Arc<Runtime>, http: Client, innertube: Arc<InnerTubeClient>) -> Result<Arc<Self>> {
        let std_listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        std_listener.set_nonblocking(true)?;
        let port = std_listener.local_addr()?.port();

        let streams: Arc<Mutex<HashMap<u64, Arc<RegisteredStream>>>> =
            Arc::new(Mutex::new(HashMap::new()));

        let proxy = Arc::new(Self {
            port,
            streams: streams.clone(),
            next_id: AtomicU64::new(1),
            http,
            innertube,
        });

        rt.spawn(async move {
            let Ok(listener) = TcpListener::from_std(std_listener) else {
                return;
            };
            loop {
                let Ok((socket, _)) = listener.accept().await else {
                    continue;
                };
                let _ = socket.set_nodelay(true);
                let map = streams.clone();
                tokio::spawn(async move {
                    let _ = handle_connection(socket, map).await;
                });
            }
        });

        Ok(proxy)
    }

    pub async fn register(&self, spec: ProxyStreamSpec, ext: &str) -> (u64, String) {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let reg = Arc::new(RegisteredStream {
            upstream: Mutex::new(UpstreamState {
                url: spec.url,
                user_agent: spec.user_agent,
                total_len: spec.content_length.filter(|&l| l > 0),
                client_used: spec.client_used.unwrap_or_default(),
                tried_clients: Vec::new(),
                reset_count: 0,
            }),
            cache: Mutex::new(BlockCache::new()),
            in_flight: Mutex::new(HashMap::new()),
            heal_lock: AsyncMutex::new(()),
            content_type: spec.content_type,
            video_id: spec.video_id,
            kind: spec.kind,
            http: self.http.clone(),
            innertube: self.innertube.clone(),
        });

        // Resolve Content-Length up front and warm block 0 so Media Foundation opens in <150ms
        let _ = reg.ensure_total_len().await;
        let warm = reg.clone();
        tokio::spawn(async move {
            let _ = warm.get_block(0).await;
        });

        self.streams.lock().unwrap().insert(id, reg);
        let local_url = format!("http://127.0.0.1:{}/stream/{id}/media.{ext}", self.port);
        (id, local_url)
    }

    pub fn unregister(&self, id: u64) {
        if let Ok(mut map) = self.streams.lock() {
            map.remove(&id);
        }
    }
}

async fn send_upstream_range(
    http: &Client,
    url: &str,
    ua: &str,
    start: u64,
    end: u64,
) -> std::result::Result<reqwest::Response, reqwest::Error> {
    let is_googlevideo = url.contains("googlevideo.com");
    let mut req = if is_googlevideo {
        let sep = if url.contains('?') { '&' } else { '?' };
        http.get(format!("{url}{sep}range={start}-{end}"))
    } else {
        http.get(url).header("Range", format!("bytes={start}-{end}"))
    };
    if !ua.is_empty() {
        req = req.header("User-Agent", ua);
    }
    req.timeout(Duration::from_secs(14)).send().await
}

fn parse_content_range_total_hdr(resp: &reqwest::Response) -> Option<u64> {
    resp.headers()
        .get("content-range")?
        .to_str()
        .ok()?
        .rsplit('/')
        .next()?
        .trim()
        .parse::<u64>()
        .ok()
}

async fn handle_connection(
    mut socket: TcpStream,
    streams: Arc<Mutex<HashMap<u64, Arc<RegisteredStream>>>>,
) -> Result<()> {
    let mut req_buf = Vec::with_capacity(2048);
    let mut chunk = [0u8; 1024];

    // Read HTTP request headers up to \r\n\r\n
    loop {
        let n = socket.read(&mut chunk).await?;
        if n == 0 {
            return Ok(());
        }
        req_buf.extend_from_slice(&chunk[..n]);
        if req_buf.windows(4).any(|w| w == b"\r\n\r\n") || req_buf.len() > 16_384 {
            break;
        }
    }

    let req_str = String::from_utf8_lossy(&req_buf);
    let mut lines = req_str.lines();
    let first_line = lines.next().unwrap_or("");
    let mut parts = first_line.split_whitespace();
    let method = parts.next().unwrap_or("GET");
    let path = parts.next().unwrap_or("/");

    // Parse /stream/{id}/...
    let stream_id = path
        .split('/')
        .nth(2)
        .and_then(|s| s.parse::<u64>().ok());

    let Some(stream_id) = stream_id else {
        let _ = socket
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await;
        return Ok(());
    };

    let reg_opt = streams.lock().unwrap().get(&stream_id).cloned();
    let Some(reg) = reg_opt else {
        let _ = socket
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await;
        return Ok(());
    };

    let mut range_hdr: Option<String> = None;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("range") {
                range_hdr = Some(v.trim().to_string());
            }
        }
    }

    let total_len_opt = reg.ensure_total_len().await;

    // Parse optional Range: bytes=start-end
    let parsed_range: Option<(u64, Option<u64>)> = range_hdr.as_deref().and_then(parse_range_header);

    if method.eq_ignore_ascii_case("HEAD") {
        let len_line = total_len_opt
            .map(|l| format!("Content-Length: {l}\r\n"))
            .unwrap_or_default();
        let headers = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nAccept-Ranges: bytes\r\n{len_line}Connection: close\r\n\r\n",
            reg.content_type
        );
        let _ = socket.write_all(headers.as_bytes()).await;
        return Ok(());
    }

    let (start, end_opt, is_partial) = match (parsed_range, total_len_opt) {
        (Some((s, Some(e))), Some(total)) if total > 0 => {
            if s >= total {
                let resp = format!(
                    "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{total}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                let _ = socket.write_all(resp.as_bytes()).await;
                return Ok(());
            }
            (s, Some(e.min(total - 1)), true)
        }
        (Some((s, None)), Some(total)) if total > 0 => {
            if s >= total {
                let resp = format!(
                    "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{total}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                let _ = socket.write_all(resp.as_bytes()).await;
                return Ok(());
            }
            (s, Some(total - 1), true)
        }
        (Some((s, e_opt)), _) => (s, e_opt, true),
        (None, Some(total)) if total > 0 => (0, Some(total - 1), false),
        (None, _) => (0, None, false),
    };

    // Fetch first needed block BEFORE sending HTTP headers so if upstream fails completely
    // we can cleanly return 502 instead of truncating a 200 response!
    let first_block_idx = start / BLOCK_SIZE;
    let first_block = match reg.get_block(first_block_idx).await {
        Ok(b) => b,
        Err(_) => {
            let _ = socket
                .write_all(
                    b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await;
            return Ok(());
        }
    };

    // Re-read total_len in case block 0 just discovered it via Content-Range
    let final_total = reg.snapshot_upstream().2;
    let final_end = end_opt.or_else(|| final_total.and_then(|t| t.checked_sub(1)));

    let header_str = if is_partial {
        match (final_end, final_total) {
            (Some(e), Some(t)) => {
                let cl = e.saturating_sub(start) + 1;
                format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Type: {}\r\nAccept-Ranges: bytes\r\nContent-Range: bytes {start}-{e}/{t}\r\nContent-Length: {cl}\r\nConnection: close\r\n\r\n",
                    reg.content_type
                )
            }
            (Some(e), None) => {
                let cl = e.saturating_sub(start) + 1;
                format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Type: {}\r\nAccept-Ranges: bytes\r\nContent-Range: bytes {start}-{e}/*\r\nContent-Length: {cl}\r\nConnection: close\r\n\r\n",
                    reg.content_type
                )
            }
            _ => format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
                reg.content_type
            ),
        }
    } else {
        let len_line = final_total
            .map(|l| format!("Content-Length: {l}\r\n"))
            .unwrap_or_default();
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nAccept-Ranges: bytes\r\n{len_line}Connection: close\r\n\r\n",
            reg.content_type
        )
    };

    if socket.write_all(header_str.as_bytes()).await.is_err() {
        return Ok(());
    }

    let mut pos = start;
    let mut cached_first = Some(first_block);

    loop {
        if let Some(e) = final_end {
            if pos > e {
                break;
            }
        }

        let b_idx = pos / BLOCK_SIZE;
        let block = if let Some(fb) = cached_first.take() {
            fb
        } else {
            match reg.get_block(b_idx).await {
                Ok(b) => b,
                Err(_) => break,
            }
        };

        if block.is_empty() {
            break;
        }

        // Trigger background 1-block prefetch so next read comes straight from RAM
        reg.prefetch_next(b_idx + 1);

        let block_start = b_idx * BLOCK_SIZE;
        let rel_start = (pos - block_start) as usize;
        if rel_start >= block.len() {
            break;
        }

        let rel_end = match final_end {
            Some(e) => {
                let remain = (e - pos + 1) as usize;
                (rel_start + remain).min(block.len())
            }
            None => block.len(),
        };

        if socket.write_all(&block[rel_start..rel_end]).await.is_err() {
            break;
        }

        let written = (rel_end - rel_start) as u64;
        pos += written;

        if (block.len() as u64) < BLOCK_SIZE {
            break;
        }
    }

    let _ = socket.shutdown().await;
    Ok(())
}

fn parse_range_header(val: &str) -> Option<(u64, Option<u64>)> {
    let trimmed = val.trim();
    let spec = trimmed.strip_prefix("bytes=")?;
    let first_range = spec.split(',').next()?.trim();
    let (s_str, e_str) = first_range.split_once('-')?;
    let start = s_str.trim().parse::<u64>().ok()?;
    let end = if e_str.trim().is_empty() {
        None
    } else {
        e_str.trim().parse::<u64>().ok()
    };
    Some((start, end))
}
