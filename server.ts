import express from 'express';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);

const PORT = Number(process.env.PORT || 3000);
const IS_PROD = process.env.NODE_ENV === 'production';

const INNERTUBE_ORIGIN = 'https://www.youtube.com';
const DESKTOP_UA =
  'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/135.0.0.0 Safari/537.36';

const VIDEO_ID_REGEX = /^[a-zA-Z0-9_-]{11}$/;
const CHANNEL_ID_REGEX = /^UC[a-zA-Z0-9_-]{22}$/;

function normalizeHttpsUrl(raw: unknown): string {
  if (typeof raw !== 'string') return '';
  const trimmed = raw.trim();
  if (!trimmed) return '';
  if (trimmed.startsWith('https://')) return trimmed;
  if (trimmed.startsWith('//')) return `https:${trimmed}`;
  return '';
}

function findChannelRenderer(node: unknown): Record<string, unknown> | null {
  if (!node || typeof node !== 'object') return null;
  if (Array.isArray(node)) {
    for (const item of node) {
      const found = findChannelRenderer(item);
      if (found) return found;
    }
    return null;
  }
  const record = node as Record<string, unknown>;
  if (record.channelRenderer && typeof record.channelRenderer === 'object') {
    return record.channelRenderer as Record<string, unknown>;
  }
  for (const val of Object.values(record)) {
    if (val && typeof val === 'object') {
      const found = findChannelRenderer(val);
      if (found) return found;
    }
  }
  return null;
}

interface InnerTubeSession {
  apiKey: string;
  clientVersion: string;
  fetchedAt: number;
}

let cachedSession: InnerTubeSession | null = null;

async function ensureInnerTubeSession(): Promise<InnerTubeSession> {
  if (cachedSession && Date.now() - cachedSession.fetchedAt < 30 * 60 * 1000) {
    return cachedSession;
  }

  const controller = new AbortController();
  const timeout = setTimeout(() => controller.abort(), 9000);
  try {
    const res = await fetch(`${INNERTUBE_ORIGIN}/`, {
      headers: {
        'User-Agent': DESKTOP_UA,
        'Accept-Language': 'en-US,en;q=0.9',
      },
      signal: controller.signal,
    });
    if (!res.ok) {
      throw new Error(`YouTube bootstrap returned HTTP ${res.status}`);
    }
    const html = await res.text();
    const keyMatch = html.match(/"INNERTUBE_API_KEY":"([^"]+)"/);
    const verMatch = html.match(/"INNERTUBE_CLIENT_VERSION":"([^"]+)"/);
    if (!keyMatch?.[1]) {
      throw new Error('Could not resolve YouTube public web session key.');
    }
    cachedSession = {
      apiKey: keyMatch[1],
      clientVersion: verMatch?.[1] || '2.20250520.01.00',
      fetchedAt: Date.now(),
    };
    return cachedSession;
  } finally {
    clearTimeout(timeout);
  }
}

interface ParsedVideoResult {
  id: string;
  title: string;
  channel: string;
  duration: string;
  durationSeconds: number;
  views: string;
  publishedText: string;
  thumbnailUrl: string;
  description: string;
  isShort?: boolean;
}

interface ParsedChannelSearchResult {
  id: string;
  name: string;
  handle: string;
  subscribers: string;
  description: string;
  avatarUrl: string;
}

function parseRelativeAgeMinutes(publishedText: string): number {
  const text = publishedText.toLowerCase().trim();
  if (!text) return Number.MAX_SAFE_INTEGER;
  if (text.includes('just now') || text.includes('live')) return 0;
  const m = text.match(/(\d+)\s*(s|sec|second|m|min|minute|h|hr|hour|d|day|w|wk|week|mo|month|y|yr|year)s?\b/);
  if (!m) return Number.MAX_SAFE_INTEGER;
  const val = Number(m[1]);
  const unit = m[2];
  if (unit.startsWith('s')) return Math.max(0.1, val / 60);
  if (unit === 'm' || unit.startsWith('min')) return val;
  if (unit.startsWith('h')) return val * 60;
  if (unit.startsWith('d')) return val * 60 * 24;
  if (unit.startsWith('w')) return val * 60 * 24 * 7;
  if (unit === 'mo' || unit.startsWith('month')) return val * 60 * 24 * 30;
  if (unit.startsWith('y')) return val * 60 * 24 * 365;
  return Number.MAX_SAFE_INTEGER;
}

function extractChannelRenderers(
  node: unknown,
  out: ParsedChannelSearchResult[],
  seen: Set<string>,
  limit = 24
): void {
  if (!node || typeof node !== 'object' || out.length >= limit) return;
  if (Array.isArray(node)) {
    for (const item of node) {
      extractChannelRenderers(item, out, seen, limit);
      if (out.length >= limit) break;
    }
    return;
  }

  const record = node as Record<string, unknown>;
  if (record.channelRenderer && typeof record.channelRenderer === 'object') {
    const ch = record.channelRenderer as Record<string, unknown>;
    const id = typeof ch.channelId === 'string' ? ch.channelId : '';
    const name = readRunsText(ch.title);
    const dedupeKey = id || name.toLowerCase();
    if (name && dedupeKey && !seen.has(dedupeKey)) {
      seen.add(dedupeKey);
      let handle = '';
      let subscribers = '';
      for (const candidate of [readRunsText(ch.subscriberCountText), readRunsText(ch.videoCountText)]) {
        if (!candidate) continue;
        if (candidate.startsWith('@') && !handle) handle = candidate;
        else if (!subscribers) subscribers = candidate;
      }
      const description = readRunsText(ch.descriptionSnippet) || '';
      const thumbs = (ch.thumbnail as { thumbnails?: Array<{ url?: string }> } | undefined)?.thumbnails;
      const avatarUrl =
        Array.isArray(thumbs) && thumbs.length > 0
          ? normalizeHttpsUrl(thumbs[thumbs.length - 1]?.url)
          : '';

      out.push({ id, name, handle, subscribers, description, avatarUrl });
    }
  }

  for (const val of Object.values(record)) {
    if (val && typeof val === 'object') {
      extractChannelRenderers(val, out, seen, limit);
      if (out.length >= limit) break;
    }
  }
}

function extractShortRenderers(
  node: unknown,
  out: ParsedVideoResult[],
  seen: Set<string>,
  limit = 30
): void {
  if (!node || typeof node !== 'object' || out.length >= limit) return;
  if (Array.isArray(node)) {
    for (const item of node) {
      extractShortRenderers(item, out, seen, limit);
      if (out.length >= limit) break;
    }
    return;
  }

  const record = node as Record<string, unknown>;

  if (record.shortsLockupViewModel && typeof record.shortsLockupViewModel === 'object') {
    const s = record.shortsLockupViewModel as Record<string, unknown>;
    const onTap = s.onTap as Record<string, unknown> | undefined;
    const cmd = onTap?.innertubeCommand as Record<string, unknown> | undefined;
    const reel = cmd?.reelWatchEndpoint as Record<string, unknown> | undefined;
    let id = typeof reel?.videoId === 'string' ? reel.videoId : '';
    if (!id && typeof s.entityId === 'string') {
      const m = s.entityId.match(/([a-zA-Z0-9_-]{11})$/);
      if (m?.[1]) id = m[1];
    }

    if (VIDEO_ID_REGEX.test(id) && !seen.has(id)) {
      const overlay = s.overlayMetadata as Record<string, unknown> | undefined;
      const primary = overlay?.primaryText as { content?: string } | undefined;
      const title =
        (typeof primary?.content === 'string' ? primary.content.trim() : '') ||
        (typeof s.accessibilityText === 'string'
          ? s.accessibilityText.split(',')[0]?.trim() || ''
          : '');

      if (title) {
        seen.add(id);
        const secondary = overlay?.secondaryText as { content?: string } | undefined;
        const secondRow = overlay?.secondRow as
          | { metadataParts?: Array<{ text?: { content?: string } }> }
          | undefined;
        const rawMeta =
          secondRow?.metadataParts?.[0]?.text?.content || secondary?.content || '';
        const metaParts = rawMeta
          .split('·')
          .map((p) => p.trim())
          .filter(Boolean);
        const views = metaParts[0] || '';
        const publishedText = metaParts[1] || '';

        const thumbOuter = s.thumbnailViewModel as Record<string, unknown> | undefined;
        const thumbInner = (thumbOuter?.thumbnailViewModel ?? thumbOuter) as
          | { image?: { sources?: Array<{ url?: string }> } }
          | undefined;
        const sources = thumbInner?.image?.sources;
        let thumbnailUrl = `https://i.ytimg.com/vi/${id}/hqdefault.jpg`;
        if (Array.isArray(sources) && sources.length > 0) {
          const picked = normalizeHttpsUrl(sources[0]?.url || sources[sources.length - 1]?.url);
          if (picked) thumbnailUrl = picked;
        }

        out.push({
          id,
          title,
          channel: '',
          duration: 'Short',
          durationSeconds: 60,
          views,
          publishedText,
          thumbnailUrl,
          description: '',
          isShort: true,
        });
      }
    }
  }

  if (record.reelItemRenderer && typeof record.reelItemRenderer === 'object') {
    const r = record.reelItemRenderer as Record<string, unknown>;
    const id = typeof r.videoId === 'string' ? r.videoId : '';
    const title = readRunsText(r.headline);
    if (VIDEO_ID_REGEX.test(id) && title && !seen.has(id)) {
      seen.add(id);
      const views = readRunsText(r.viewCountText);
      const thumbs = (r.thumbnail as { thumbnails?: Array<{ url?: string }> } | undefined)?.thumbnails;
      const thumbnailUrl =
        (Array.isArray(thumbs) && thumbs.length > 0
          ? normalizeHttpsUrl(thumbs[thumbs.length - 1]?.url)
          : '') || `https://i.ytimg.com/vi/${id}/hqdefault.jpg`;

      out.push({
        id,
        title,
        channel: '',
        duration: 'Short',
        durationSeconds: 60,
        views,
        publishedText: '',
        thumbnailUrl,
        description: '',
        isShort: true,
      });
    }
  }

  for (const val of Object.values(record)) {
    if (val && typeof val === 'object') {
      extractShortRenderers(val, out, seen, limit);
      if (out.length >= limit) break;
    }
  }
}

function readRunsText(obj: unknown): string {
  if (!obj || typeof obj !== 'object') return '';
  const record = obj as Record<string, unknown>;
  if (typeof record.simpleText === 'string') return record.simpleText;
  if (Array.isArray(record.runs)) {
    return record.runs
      .map((r) =>
        r && typeof r === 'object' && typeof (r as Record<string, unknown>).text === 'string'
          ? (r as Record<string, unknown>).text
          : ''
      )
      .join('');
  }
  return '';
}

function parseClockToSeconds(clock: string): number {
  const parts = clock
    .split(':')
    .map((p) => Number(p.trim()))
    .filter((n) => Number.isFinite(n));
  if (parts.length === 3) return parts[0] * 3600 + parts[1] * 60 + parts[2];
  if (parts.length === 2) return parts[0] * 60 + parts[1];
  return 0;
}

function extractVideoRenderers(
  node: unknown,
  out: ParsedVideoResult[],
  seen: Set<string>,
  limit = 30
): void {
  if (!node || typeof node !== 'object' || out.length >= limit) return;
  if (Array.isArray(node)) {
    for (const item of node) {
      extractVideoRenderers(item, out, seen, limit);
      if (out.length >= limit) break;
    }
    return;
  }

  const record = node as Record<string, unknown>;
  const candidates: Array<Record<string, unknown> | null> = [];

  if (record.videoRenderer && typeof record.videoRenderer === 'object') {
    candidates.push(record.videoRenderer as Record<string, unknown>);
  }
  if (record.compactVideoRenderer && typeof record.compactVideoRenderer === 'object') {
    candidates.push(record.compactVideoRenderer as Record<string, unknown>);
  }
  if (record.richItemRenderer && typeof record.richItemRenderer === 'object') {
    const content = (record.richItemRenderer as Record<string, unknown>).content as
      | Record<string, unknown>
      | undefined;
    if (content?.videoRenderer && typeof content.videoRenderer === 'object') {
      candidates.push(content.videoRenderer as Record<string, unknown>);
    }
  }

  for (const vr of candidates) {
    if (!vr || out.length >= limit) continue;
    const id = typeof vr.videoId === 'string' ? vr.videoId : '';
    if (!VIDEO_ID_REGEX.test(id) || seen.has(id)) continue;

    const title = readRunsText(vr.title);
    if (!title) continue;

    seen.add(id);
    const channel =
      readRunsText(vr.ownerText) ||
      readRunsText(vr.longBylineText) ||
      readRunsText(vr.shortBylineText) ||
      '';
    const duration = readRunsText(vr.lengthText) || '';
    const views = readRunsText(vr.shortViewCountText) || readRunsText(vr.viewCountText) || '';
    const publishedText = readRunsText(vr.publishedTimeText) || '';
    const description =
      readRunsText(vr.detailedMetadataSnippets) || readRunsText(vr.descriptionSnippet) || '';

    let thumbnailUrl = `https://i.ytimg.com/vi/${id}/hqdefault.jpg`;
    const thumbObj = vr.thumbnail as { thumbnails?: Array<{ url?: string }> } | undefined;
    if (thumbObj?.thumbnails && thumbObj.thumbnails.length > 0) {
      const best = thumbObj.thumbnails[thumbObj.thumbnails.length - 1]?.url;
      if (typeof best === 'string' && best.startsWith('https://')) {
        thumbnailUrl = best;
      }
    }

    out.push({
      id,
      title,
      channel,
      duration,
      durationSeconds: parseClockToSeconds(duration),
      views,
      publishedText,
      thumbnailUrl,
      description,
    });
  }

  if (record.lockupViewModel && typeof record.lockupViewModel === 'object') {
    const lvm = record.lockupViewModel as Record<string, unknown>;
    const contentType = typeof lvm.contentType === 'string' ? lvm.contentType : '';
    const id = typeof lvm.contentId === 'string' ? lvm.contentId : '';
    if (
      (contentType === 'LOCKUP_CONTENT_TYPE_VIDEO' || !contentType) &&
      VIDEO_ID_REGEX.test(id) &&
      !seen.has(id)
    ) {
      const meta = (lvm.metadata as Record<string, unknown> | undefined)?.lockupMetadataViewModel as
        | Record<string, unknown>
        | undefined;
      const titleObj = meta?.title as Record<string, unknown> | undefined;
      const title = typeof titleObj?.content === 'string' ? titleObj.content : '';
      if (title) {
        seen.add(id);
        const rows = (
          (meta?.metadata as Record<string, unknown> | undefined)?.contentMetadataViewModel as
            | Record<string, unknown>
            | undefined
        )?.metadataRows as Array<{ metadataParts?: Array<{ text?: { content?: string } }> }> | undefined;

        const channel = rows?.[0]?.metadataParts?.[0]?.text?.content || '';
        const views = rows?.[1]?.metadataParts?.[0]?.text?.content || '';
        const publishedText = rows?.[1]?.metadataParts?.[1]?.text?.content || '';

        const thumbModel = (lvm.contentImage as Record<string, unknown> | undefined)
          ?.thumbnailViewModel as Record<string, unknown> | undefined;
        const sources = (thumbModel?.image as { sources?: Array<{ url?: string }> } | undefined)?.sources;
        let thumbnailUrl = `https://i.ytimg.com/vi/${id}/hqdefault.jpg`;
        if (Array.isArray(sources) && sources.length > 0) {
          const best = sources[sources.length - 1]?.url;
          if (typeof best === 'string' && best.startsWith('https://')) {
            thumbnailUrl = best;
          }
        }

        let duration = '';
        const overlays = thumbModel?.overlays as Array<Record<string, unknown>> | undefined;
        if (Array.isArray(overlays)) {
          for (const ov of overlays) {
            const badges = (ov.thumbnailBottomOverlayViewModel as Record<string, unknown> | undefined)
              ?.badges as Array<Record<string, unknown>> | undefined;
            const badgeText = (badges?.[0]?.thumbnailBadgeViewModel as Record<string, unknown> | undefined)
              ?.text;
            if (typeof badgeText === 'string' && badgeText.includes(':')) {
              duration = badgeText;
              break;
            }
          }
        }

        out.push({
          id,
          title,
          channel,
          duration,
          durationSeconds: parseClockToSeconds(duration),
          views,
          publishedText,
          thumbnailUrl,
          description: '',
        });
      }
    }
  }

  for (const val of Object.values(record)) {
    if (val && typeof val === 'object') {
      extractVideoRenderers(val, out, seen, limit);
      if (out.length >= limit) break;
    }
  }
}

let innerTubePostBlockedUntil = 0;

async function postInnerTube(
  endpoint: 'search' | 'player' | 'browse' | 'next',
  payload: Record<string, unknown>,
  userAgent: string,
  clientNameHeader: string,
  clientVersionHeader: string
): Promise<Record<string, unknown>> {
  if (Date.now() < innerTubePostBlockedUntil) {
    throw new Error(`InnerTube ${endpoint} temporarily bypassed`);
  }
  const session = await ensureInnerTubeSession();
  const controller = new AbortController();
  const timeout = setTimeout(() => controller.abort(), 3000);
  try {
    const res = await fetch(
      `${INNERTUBE_ORIGIN}/youtubei/v1/${endpoint}?key=${encodeURIComponent(session.apiKey)}&prettyPrint=false`,
      {
        method: 'POST',
        headers: {
          'Content-Type': 'application/json',
          'User-Agent': userAgent,
          'X-YouTube-Client-Name': clientNameHeader,
          'X-YouTube-Client-Version': clientVersionHeader,
          Origin: INNERTUBE_ORIGIN,
          Referer: `${INNERTUBE_ORIGIN}/`,
        },
        body: JSON.stringify(payload),
        signal: controller.signal,
      }
    );
    if (!res.ok) {
      if (res.status === 403 || res.status === 429) {
        innerTubePostBlockedUntil = Date.now() + 10 * 60 * 1000;
      }
      throw new Error(`InnerTube ${endpoint} returned HTTP ${res.status}`);
    }
    return (await res.json()) as Record<string, unknown>;
  } finally {
    clearTimeout(timeout);
  }
}

function extractEmbeddedJson(html: string, marker: string): Record<string, unknown> | null {
  const idx = html.indexOf(marker);
  if (idx === -1) return null;
  const start = html.indexOf('{', idx + marker.length);
  if (start === -1) return null;

  let depth = 0;
  let inString = false;
  let escaped = false;
  for (let i = start; i < html.length; i++) {
    const ch = html[i];
    if (inString) {
      if (escaped) {
        escaped = false;
      } else if (ch === '\\') {
        escaped = true;
      } else if (ch === '"') {
        inString = false;
      }
    } else {
      if (ch === '"') {
        inString = true;
      } else if (ch === '{') {
        depth++;
      } else if (ch === '}') {
        depth--;
        if (depth === 0) {
          try {
            return JSON.parse(html.slice(start, i + 1)) as Record<string, unknown>;
          } catch {
            return null;
          }
        }
      }
    }
  }
  return null;
}

async function fetchPublicWebJson(
  urlPath: string,
  marker: 'var ytInitialData' | 'var ytInitialPlayerResponse'
): Promise<Record<string, unknown>> {
  const controller = new AbortController();
  const timeout = setTimeout(() => controller.abort(), 9000);
  try {
    const res = await fetch(`${INNERTUBE_ORIGIN}${urlPath}`, {
      headers: {
        'User-Agent': DESKTOP_UA,
        'Accept-Language': 'en-US,en;q=0.9',
      },
      signal: controller.signal,
    });
    if (!res.ok) {
      throw new Error(`YouTube web request returned HTTP ${res.status}`);
    }
    const html = await res.text();
    const parsed =
      extractEmbeddedJson(html, marker) ||
      extractEmbeddedJson(html, marker.replace('var ', ''));
    if (!parsed) {
      throw new Error(`Could not extract ${marker} from YouTube response`);
    }
    return parsed;
  } finally {
    clearTimeout(timeout);
  }
}

function formatDurationSeconds(secStr: unknown): string {
  const total = Number(secStr);
  if (!Number.isFinite(total) || total <= 0) return '0:00';
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = Math.floor(total % 60);
  if (h > 0) return `${h}:${String(m).padStart(2, '0')}:${String(s).padStart(2, '0')}`;
  return `${m}:${String(s).padStart(2, '0')}`;
}

async function createServer() {
  const app = express();
  app.use(express.json({ limit: '1mb' }));

  app.get('/api/health', (_req, res) => {
    res.json({ ok: true });
  });

  app.get('/api/innertube/browse', async (req, res) => {
    const rawTopic = typeof req.query.topic === 'string' ? req.query.topic.trim() : '';
    const videos: ParsedVideoResult[] = [];
    const seen = new Set<string>();

    try {
      const isDefaultHome = !rawTopic || rawTopic === 'all';
      const fallbackQuery =
        !isDefaultHome && rawTopic.length <= 60 ? rawTopic : 'trending videos today';

      if (Date.now() >= innerTubePostBlockedUntil) {
        try {
          const session = await ensureInnerTubeSession();
          const webContext = {
            client: {
              clientName: 'WEB',
              clientVersion: session.clientVersion,
              hl: 'en',
              gl: 'US',
              platform: 'DESKTOP',
              userAgent: DESKTOP_UA,
            },
          };

          if (isDefaultHome) {
            for (const browseId of ['FEwhat_to_watch', 'FEtrending']) {
              try {
                const data = await postInnerTube(
                  'browse',
                  { context: webContext, browseId },
                  DESKTOP_UA,
                  '1',
                  session.clientVersion
                );
                extractVideoRenderers(data, videos, seen, 30);
                if (videos.length >= 12) break;
              } catch {
                // Try next public feed endpoint
              }
            }
          }

          if (videos.length < 8 && !isDefaultHome) {
            try {
              const data = await postInnerTube(
                'search',
                { context: webContext, query: fallbackQuery },
                DESKTOP_UA,
                '1',
                session.clientVersion
              );
              extractVideoRenderers(data, videos, seen, 30);
            } catch {
              // Fall back to YouTube public web initial InnerTube payload
            }
          }
        } catch {
          // Fall back directly to public web ytInitialData
        }
      }

      if (videos.length < 8) {
        if (isDefaultHome) {
          const seedQueries = [
            'trending videos today',
            'technology review',
            'popular music videos',
            'gaming highlights',
          ];
          const batches = await Promise.all(
            seedQueries.map(async (q) => {
              const batch: ParsedVideoResult[] = [];
              const localSeen = new Set<string>();
              try {
                const webData = await fetchPublicWebJson(
                  `/results?search_query=${encodeURIComponent(q)}`,
                  'var ytInitialData'
                );
                extractVideoRenderers(webData, batch, localSeen, 10);
              } catch {
                // skip failed seed
              }
              return batch;
            })
          );
          for (let r = 0; r < 8 && videos.length < 28; r++) {
            for (const batch of batches) {
              const item = batch[r];
              if (item && !seen.has(item.id)) {
                seen.add(item.id);
                videos.push(item);
                if (videos.length >= 28) break;
              }
            }
          }
        } else {
          const searchPath = `/results?search_query=${encodeURIComponent(fallbackQuery)}`;
          const webData = await fetchPublicWebJson(searchPath, 'var ytInitialData');
          extractVideoRenderers(webData, videos, seen, 30);
        }
      }

      res.json({ videos });
    } catch (err) {
      res.status(502).json({
        error: err instanceof Error ? err.message : 'Unable to reach YouTube public API.',
        videos: [],
      });
    }
  });

  app.post('/api/innertube/recommendations', async (req, res) => {
    const body = (req.body ?? {}) as {
      seedIds?: unknown;
      watchedIds?: unknown;
      channels?: unknown;
    };

    const seedIds = Array.isArray(body.seedIds)
      ? body.seedIds
          .filter((id): id is string => typeof id === 'string' && VIDEO_ID_REGEX.test(id))
          .slice(0, 3)
      : [];

    const watchedSet = new Set<string>(
      Array.isArray(body.watchedIds)
        ? body.watchedIds
            .filter((id): id is string => typeof id === 'string' && VIDEO_ID_REGEX.test(id))
            .slice(0, 50)
        : []
    );

    const channelAffinities = new Map<string, number>();
    if (body.channels && typeof body.channels === 'object' && !Array.isArray(body.channels)) {
      for (const [ch, count] of Object.entries(body.channels as Record<string, unknown>)) {
        if (typeof ch === 'string' && typeof count === 'number' && Number.isFinite(count)) {
          channelAffinities.set(ch.toLowerCase(), Math.min(8, Math.max(0, count)));
        }
      }
    }

    if (seedIds.length === 0) {
      res.json({ videos: [], personalized: false });
      return;
    }

    try {
      const fetchRelatedForSeed = async (videoId: string): Promise<ParsedVideoResult[]> => {
        const list: ParsedVideoResult[] = [];
        const seen = new Set<string>([videoId]);

        if (Date.now() >= innerTubePostBlockedUntil) {
          try {
            const session = await ensureInnerTubeSession();
            const data = await postInnerTube(
              'next',
              {
                context: {
                  client: {
                    clientName: 'WEB',
                    clientVersion: session.clientVersion,
                    hl: 'en',
                    gl: 'US',
                    platform: 'DESKTOP',
                    userAgent: DESKTOP_UA,
                  },
                },
                videoId,
              },
              DESKTOP_UA,
              '1',
              session.clientVersion
            );
            extractVideoRenderers(data, list, seen, 24);
          } catch {
            // Fall back to official watch page ytInitialData related recommendations
          }
        }

        if (list.length === 0) {
          try {
            const webData = await fetchPublicWebJson(`/watch?v=${videoId}`, 'var ytInitialData');
            extractVideoRenderers(webData, list, seen, 24);
          } catch {
            // Skip failed seed cleanly
          }
        }
        return list;
      };

      const batches = await Promise.all(seedIds.map((id) => fetchRelatedForSeed(id)));
      const scored = new Map<string, { score: number; video: ParsedVideoResult }>();

      batches.forEach((batch, seedIdx) => {
        const recencyWeight = seedIdx === 0 ? 1.0 : seedIdx === 1 ? 0.72 : 0.5;
        batch.forEach((video, rank) => {
          if (watchedSet.has(video.id)) return;
          const rankScore = Math.max(1, 24 - rank) * recencyWeight;
          const chanBoost = (channelAffinities.get(video.channel.toLowerCase()) || 0) * 3.5;

          const existing = scored.get(video.id);
          if (existing) {
            existing.score += rankScore + 12;
          } else {
            scored.set(video.id, { score: rankScore + chanBoost, video });
          }
        });
      });

      const sorted = Array.from(scored.values()).sort((a, b) => b.score - a.score);

      // Creator diversity interleaving (max 2 consecutive/top slots per channel before overflow)
      const finalVideos: ParsedVideoResult[] = [];
      const deferred: ParsedVideoResult[] = [];
      const chanCounts = new Map<string, number>();

      for (const { video } of sorted) {
        const key = video.channel.toLowerCase();
        const used = chanCounts.get(key) ?? 0;
        if (used < 2) {
          chanCounts.set(key, used + 1);
          finalVideos.push(video);
        } else {
          deferred.push(video);
        }
        if (finalVideos.length >= 28) break;
      }

      for (const video of deferred) {
        if (finalVideos.length >= 28) break;
        finalVideos.push(video);
      }

      res.json({
        videos: finalVideos,
        personalized: finalVideos.length > 0,
        seedCount: seedIds.length,
      });
    } catch (err) {
      res.status(502).json({
        error: err instanceof Error ? err.message : 'Unable to fetch YouTube recommendations.',
        videos: [],
        personalized: false,
      });
    }
  });

  app.get('/api/innertube/search', async (req, res) => {
    const rawQuery = typeof req.query.q === 'string' ? req.query.q.trim() : '';
    const rawFilter = typeof req.query.filter === 'string' ? req.query.filter.trim().toLowerCase() : 'relevance';
    const filter: 'relevance' | 'latest' | 'channels' | 'shorts' =
      rawFilter === 'latest' || rawFilter === 'channels' || rawFilter === 'shorts'
        ? rawFilter
        : 'relevance';

    if (!rawQuery || rawQuery.length > 140) {
      res.status(400).json({ error: 'Search query must be between 1 and 140 characters.' });
      return;
    }

    const fetchSearchPayload = async (params?: string): Promise<Record<string, unknown>> => {
      if (Date.now() >= innerTubePostBlockedUntil) {
        try {
          const session = await ensureInnerTubeSession();
          const body: Record<string, unknown> = {
            context: {
              client: {
                clientName: 'WEB',
                clientVersion: session.clientVersion,
                hl: 'en',
                gl: 'US',
                platform: 'DESKTOP',
                userAgent: DESKTOP_UA,
              },
            },
            query: rawQuery,
          };
          if (params) body.params = params;
          return await postInnerTube('search', body, DESKTOP_UA, '1', session.clientVersion);
        } catch {
          // Fall back to public web /results initial InnerTube JSON
        }
      }
      const spQuery = params ? `&sp=${encodeURIComponent(params)}` : '';
      return fetchPublicWebJson(
        `/results?search_query=${encodeURIComponent(rawQuery)}${spQuery}`,
        'var ytInitialData'
      );
    };

    try {
      if (filter === 'channels') {
        const channels: ParsedChannelSearchResult[] = [];
        const seen = new Set<string>();
        const data = await fetchSearchPayload('EgIQAg==');
        extractChannelRenderers(data, channels, seen, 24);
        res.json({ query: rawQuery, filter, videos: [], channels });
        return;
      }

      if (filter === 'shorts') {
        const videos: ParsedVideoResult[] = [];
        const seen = new Set<string>();
        const data = await fetchSearchPayload('EgIQCQ==');
        extractShortRenderers(data, videos, seen, 30);
        if (videos.length === 0) {
          // Fallback to regular video renderers if YouTube returned videoRenderer inside Shorts filter
          extractVideoRenderers(data, videos, seen, 30);
        }
        res.json({ query: rawQuery, filter, videos, channels: [] });
        return;
      }

      if (filter === 'latest') {
        const videos: ParsedVideoResult[] = [];
        const seen = new Set<string>();
        // YouTube official Upload Date: This Week (EgIIAw==), falling back to This Month (EgIIBA==) then unscoped
        for (const sp of ['EgIIAw==', 'EgIIBA==', undefined]) {
          try {
            const data = await fetchSearchPayload(sp);
            extractVideoRenderers(data, videos, seen, 30);
            if (videos.length >= 10) break;
          } catch {
            // Try next wider window
          }
        }
        videos.sort(
          (a, b) =>
            parseRelativeAgeMinutes(a.publishedText) - parseRelativeAgeMinutes(b.publishedText)
        );
        res.json({ query: rawQuery, filter, videos, channels: [] });
        return;
      }

      // Most Relevant (default YouTube official relevance ranking)
      const videos: ParsedVideoResult[] = [];
      const seen = new Set<string>();
      const data = await fetchSearchPayload(undefined);
      extractVideoRenderers(data, videos, seen, 30);
      res.json({ query: rawQuery, filter, videos, channels: [] });
    } catch (err) {
      res.status(502).json({
        error: err instanceof Error ? err.message : 'Unable to reach YouTube search.',
        videos: [],
        channels: [],
      });
    }
  });

  app.get('/api/innertube/player', async (req, res) => {
    const videoId = typeof req.query.videoId === 'string' ? req.query.videoId.trim() : '';
    if (!VIDEO_ID_REGEX.test(videoId)) {
      res.status(400).json({ error: 'Invalid YouTube videoId format.' });
      return;
    }

    try {
      let data: Record<string, unknown> | null = null;

      // Try IOS native client first (returns real captionTracks + formats reliably without API key)
      try {
        const controller = new AbortController();
        const timer = setTimeout(() => controller.abort(), 5000);
        try {
          const iosRes = await fetch(`${INNERTUBE_ORIGIN}/youtubei/v1/player?prettyPrint=false`, {
            method: 'POST',
            headers: {
              'Content-Type': 'application/json',
              'User-Agent':
                'com.google.ios.youtube/20.10.4 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)',
              'X-YouTube-Client-Name': '5',
              'X-YouTube-Client-Version': '20.10.4',
              Origin: INNERTUBE_ORIGIN,
            },
            body: JSON.stringify({
              context: {
                client: {
                  clientName: 'IOS',
                  clientVersion: '20.10.4',
                  deviceMake: 'Apple',
                  deviceModel: 'iPhone16,2',
                  osName: 'iPhone',
                  osVersion: '18.3.2.22D82',
                  hl: 'en',
                  gl: 'US',
                },
              },
              videoId,
              contentCheckOk: true,
              racyCheckOk: true,
            }),
            signal: controller.signal,
          });
          if (iosRes.ok) {
            const candidate = (await iosRes.json()) as Record<string, unknown>;
            if ((candidate.playabilityStatus as { status?: string } | undefined)?.status === 'OK') {
              data = candidate;
            }
          }
        } finally {
          clearTimeout(timer);
        }
      } catch {
        // Fall through to ANDROID_VR / WEB
      }

      if (!data) {
        try {
          const session = await ensureInnerTubeSession();
          try {
            data = await postInnerTube(
              'player',
              {
                context: {
                  client: {
                    clientName: 'ANDROID_VR',
                    clientVersion: '1.60.19',
                    deviceMake: 'Oculus',
                    deviceModel: 'Quest 3',
                    androidSdkVersion: 32,
                    osName: 'Android',
                    osVersion: '12L',
                    hl: 'en',
                    gl: 'US',
                  },
                },
                videoId,
                contentCheckOk: true,
                racyCheckOk: true,
              },
              'com.google.android.apps.youtube.vr.oculus/1.60.19 (Linux; U; Android 12L; eureka-user Build/SQ3A.220605.009.A1) gzip',
              '28',
              '1.60.19'
            );
          } catch {
            data = await postInnerTube(
              'player',
              {
                context: {
                  client: {
                    clientName: 'WEB',
                    clientVersion: session.clientVersion,
                    hl: 'en',
                    gl: 'US',
                    platform: 'DESKTOP',
                  },
                },
                videoId,
                contentCheckOk: true,
                racyCheckOk: true,
              },
              DESKTOP_UA,
              '1',
              session.clientVersion
            );
          }
        } catch {
          // Fall back to public watch page initial player payload
        }
      }

      if (!data) {
        data = await fetchPublicWebJson(`/watch?v=${videoId}`, 'var ytInitialPlayerResponse');
      }

      const playability = (data.playabilityStatus ?? {}) as Record<string, unknown>;
      const details = (data.videoDetails ?? {}) as Record<string, unknown>;
      const streaming = (data.streamingData ?? {}) as {
        formats?: Array<Record<string, unknown>>;
        adaptiveFormats?: Array<Record<string, unknown>>;
      };

      const rawCaptionTracks = (
        (data.captions as Record<string, unknown> | undefined)
          ?.playerCaptionsTracklistRenderer as
          | { captionTracks?: Array<Record<string, unknown>> }
          | undefined
      )?.captionTracks;

      const captionSeen = new Set<string>();
      const captionTracks: Array<{ code: string; label: string; isAuto: boolean }> = [];
      if (Array.isArray(rawCaptionTracks)) {
        for (const t of rawCaptionTracks) {
          const code = typeof t.languageCode === 'string' ? t.languageCode.trim() : '';
          const label = readRunsText(t.name) || code;
          const isAuto = t.kind === 'asr';
          const key = `${code}|${isAuto ? 'asr' : 'manual'}`;
          if (!code || captionSeen.has(key)) continue;
          captionSeen.add(key);
          captionTracks.push({ code, label, isAuto });
        }
      }

      const rawFormats = [
        ...(Array.isArray(streaming.formats) ? streaming.formats : []),
        ...(Array.isArray(streaming.adaptiveFormats) ? streaming.adaptiveFormats : []),
      ];

      const formats = rawFormats.slice(0, 16).map((f) => ({
        itag: Number(f.itag || 0),
        qualityLabel:
          typeof f.qualityLabel === 'string'
            ? f.qualityLabel
            : typeof f.audioQuality === 'string'
              ? f.audioQuality.replace('AUDIO_QUALITY_', 'Audio ')
              : 'Adaptive',
        mimeType: typeof f.mimeType === 'string' ? f.mimeType.split(';')[0] : 'video/mp4',
        codecs:
          typeof f.mimeType === 'string' && f.mimeType.includes('codecs=')
            ? f.mimeType.split('codecs=')[1]?.replace(/"/g, '') || ''
            : '',
        bitrate: Number(f.bitrate || 0),
        fps: typeof f.fps === 'number' ? f.fps : undefined,
        contentLength: typeof f.contentLength === 'string' ? Number(f.contentLength) : undefined,
        url: typeof f.url === 'string' && f.url.startsWith('https://') ? f.url : undefined,
      }));

      res.json({
        playabilityStatus: typeof playability.status === 'string' ? playability.status : 'UNKNOWN',
        videoDetails: {
          id: videoId,
          title: typeof details.title === 'string' ? details.title : '',
          channel: typeof details.author === 'string' ? details.author : '',
          lengthSeconds: Number(details.lengthSeconds || 0),
          duration: formatDurationSeconds(details.lengthSeconds),
          shortDescription: typeof details.shortDescription === 'string' ? details.shortDescription : '',
        },
        captionTracks,
        formats,
      });
    } catch (err) {
      res.status(502).json({
        error: err instanceof Error ? err.message : 'Unable to fetch video metadata.',
        captionTracks: [],
        formats: [],
      });
    }
  });

  app.get('/api/innertube/channel', async (req, res) => {
    const rawQuery = typeof req.query.q === 'string' ? req.query.q.trim() : '';
    if (!rawQuery || rawQuery.length > 120) {
      res.status(400).json({ error: 'Channel name or ID must be between 1 and 120 characters.' });
      return;
    }

    try {
      let channelId = CHANNEL_ID_REGEX.test(rawQuery) ? rawQuery : '';
      let name = rawQuery;
      let handle = '';
      let subscribers = '';
      let description = '';
      let avatarUrl = '';
      let bannerUrl = '';

      if (!channelId) {
        const searchData = await fetchPublicWebJson(
          `/results?search_query=${encodeURIComponent(rawQuery)}&sp=EgIQAg%3D%3D`,
          'var ytInitialData'
        );
        const renderer = findChannelRenderer(searchData);
        if (renderer) {
          const cid = typeof renderer.channelId === 'string' ? renderer.channelId : '';
          if (CHANNEL_ID_REGEX.test(cid)) {
            channelId = cid;
          }
          const resolvedName = readRunsText(renderer.title);
          if (resolvedName) name = resolvedName;

          const subA = readRunsText(renderer.subscriberCountText);
          const subB = readRunsText(renderer.videoCountText);
          for (const candidate of [subA, subB]) {
            if (!candidate) continue;
            if (candidate.startsWith('@') && !handle) {
              handle = candidate;
            } else if (!subscribers) {
              subscribers = candidate;
            }
          }

          description = readRunsText(renderer.descriptionSnippet) || '';
          const thumbs = (renderer.thumbnail as { thumbnails?: Array<{ url?: string }> } | undefined)
            ?.thumbnails;
          if (Array.isArray(thumbs) && thumbs.length > 0) {
            avatarUrl = normalizeHttpsUrl(thumbs[thumbs.length - 1]?.url);
          }
        }
      }

      const videos: ParsedVideoResult[] = [];
      const seen = new Set<string>();

      if (channelId && CHANNEL_ID_REGEX.test(channelId)) {
        try {
          const channelData = await fetchPublicWebJson(
            `/channel/${channelId}/videos`,
            'var ytInitialData'
          );

          const metadata = (channelData.metadata as Record<string, unknown> | undefined)
            ?.channelMetadataRenderer as Record<string, unknown> | undefined;
          if (metadata) {
            if (typeof metadata.title === 'string' && metadata.title.trim()) {
              name = metadata.title.trim();
            }
            if (typeof metadata.description === 'string' && metadata.description.trim()) {
              description = metadata.description.trim();
            }
            if (!avatarUrl) {
              const metaThumbs = (
                metadata.avatar as { thumbnails?: Array<{ url?: string }> } | undefined
              )?.thumbnails;
              if (Array.isArray(metaThumbs) && metaThumbs.length > 0) {
                avatarUrl = normalizeHttpsUrl(metaThumbs[metaThumbs.length - 1]?.url);
              }
            }
          }

          const header = channelData.header as Record<string, unknown> | undefined;
          const pageHeaderVm = (
            (header?.pageHeaderRenderer as Record<string, unknown> | undefined)?.content as
              | Record<string, unknown>
              | undefined
          )?.pageHeaderViewModel as Record<string, unknown> | undefined;

          if (pageHeaderVm) {
            const bannerSources = (
              (
                (pageHeaderVm.banner as Record<string, unknown> | undefined)
                  ?.imageBannerViewModel as Record<string, unknown> | undefined
              )?.image as { sources?: Array<{ url?: string }> } | undefined
            )?.sources;
            if (Array.isArray(bannerSources) && bannerSources.length > 0) {
              bannerUrl = normalizeHttpsUrl(bannerSources[bannerSources.length - 1]?.url);
            }

            if (!avatarUrl) {
              const avatarSources = (
                (
                  (
                    (pageHeaderVm.image as Record<string, unknown> | undefined)
                      ?.decoratedAvatarViewModel as Record<string, unknown> | undefined
                  )?.avatar as Record<string, unknown> | undefined
                )?.avatarViewModel as Record<string, unknown> | undefined
              )?.image as { sources?: Array<{ url?: string }> } | undefined;
              if (Array.isArray(avatarSources?.sources) && avatarSources.sources.length > 0) {
                avatarUrl = normalizeHttpsUrl(
                  avatarSources.sources[avatarSources.sources.length - 1]?.url
                );
              }
            }

            const metaRows = (
              (pageHeaderVm.metadata as Record<string, unknown> | undefined)
                ?.contentMetadataViewModel as Record<string, unknown> | undefined
            )?.metadataRows as
              | Array<{ metadataParts?: Array<{ text?: { content?: string } }> }>
              | undefined;
            if (Array.isArray(metaRows)) {
              for (const row of metaRows) {
                for (const part of row.metadataParts ?? []) {
                  const text = part?.text?.content?.trim() || '';
                  if (!text) continue;
                  if (text.startsWith('@') && !handle) handle = text;
                  else if (text.toLowerCase().includes('subscriber') && !subscribers) {
                    subscribers = text;
                  }
                }
              }
            }
          }

          if (!bannerUrl) {
            const c4Thumbs = (
              (header?.c4TabbedHeaderRenderer as Record<string, unknown> | undefined)?.banner as
                | { thumbnails?: Array<{ url?: string }> }
                | undefined
            )?.thumbnails;
            if (Array.isArray(c4Thumbs) && c4Thumbs.length > 0) {
              bannerUrl = normalizeHttpsUrl(c4Thumbs[c4Thumbs.length - 1]?.url);
            }
          }

          extractVideoRenderers(channelData, videos, seen, 30);
        } catch {
          // Fall back to search for uploads if channel page fetch fails
        }
      }

      if (videos.length === 0) {
        const fallbackData = await fetchPublicWebJson(
          `/results?search_query=${encodeURIComponent(name || rawQuery)}`,
          'var ytInitialData'
        );
        extractVideoRenderers(fallbackData, videos, seen, 24);
      }

      for (const v of videos) {
        if (!v.channel) v.channel = name;
      }

      res.json({
        profile: {
          id: channelId,
          name,
          handle,
          subscribers,
          description,
          avatarUrl,
          bannerUrl,
        },
        videos,
      });
    } catch (err) {
      res.status(502).json({
        error: err instanceof Error ? err.message : 'Unable to load channel from YouTube.',
        profile: {
          id: '',
          name: rawQuery,
          handle: '',
          subscribers: '',
          description: '',
          avatarUrl: '',
          bannerUrl: '',
        },
        videos: [],
      });
    }
  });

  app.get('/api/innertube/engagement', async (req, res) => {
    const videoId = typeof req.query.videoId === 'string' ? req.query.videoId.trim() : '';
    if (!VIDEO_ID_REGEX.test(videoId)) {
      res.status(400).json({ error: 'Invalid YouTube videoId format.' });
      return;
    }

    const formatCompactCount = (n: number): string => {
      if (!Number.isFinite(n) || n <= 0) return '0';
      if (n >= 1_000_000_000) return `${(n / 1_000_000_000).toFixed(1).replace(/\.0$/, '')}B`;
      if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1).replace(/\.0$/, '')}M`;
      if (n >= 1_000) return `${(n / 1_000).toFixed(1).replace(/\.0$/, '')}K`;
      return String(Math.round(n));
    };

    const findCommentToken = (node: unknown): string | null => {
      if (!node || typeof node !== 'object') return null;
      if (Array.isArray(node)) {
        for (const item of node) {
          const found = findCommentToken(item);
          if (found) return found;
        }
        return null;
      }
      const rec = node as Record<string, unknown>;
      if (
        rec.targetId === 'comments-section' ||
        rec.sectionIdentifier === 'comment-item-section'
      ) {
        const m = JSON.stringify(rec).match(/"token":"([^"]+)"/);
        if (m?.[1]) return m[1];
      }
      for (const val of Object.values(rec)) {
        const found = findCommentToken(val);
        if (found) return found;
      }
      return null;
    };

    const findWatchStats = (
      node: unknown,
      acc: { likeTitle: string; commentCountText: string }
    ): void => {
      if (!node || typeof node !== 'object') return;
      if (Array.isArray(node)) {
        for (const item of node) findWatchStats(item, acc);
        return;
      }
      const rec = node as Record<string, unknown>;
      if (!acc.likeTitle && rec.segmentedLikeDislikeButtonViewModel) {
        const m = JSON.stringify(rec.segmentedLikeDislikeButtonViewModel).match(/"title":"([^"]+)"/);
        if (m?.[1]) acc.likeTitle = m[1];
      }
      if (!acc.commentCountText && rec.commentsEntryPointHeaderRenderer) {
        const hdr = rec.commentsEntryPointHeaderRenderer as Record<string, unknown>;
        const txt = readRunsText(hdr.commentCount);
        if (txt) acc.commentCountText = txt;
      }
      for (const val of Object.values(rec)) {
        if (acc.likeTitle && acc.commentCountText) return;
        findWatchStats(val, acc);
      }
    };

    try {
      const rydPromise = (async () => {
        const controller = new AbortController();
        const timer = setTimeout(() => controller.abort(), 5000);
        try {
          const r = await fetch(
            `https://returnyoutubedislikeapi.com/votes?videoId=${encodeURIComponent(videoId)}`,
            {
              headers: { 'User-Agent': DESKTOP_UA },
              signal: controller.signal,
            }
          );
          if (!r.ok) return null;
          return (await r.json()) as { likes?: number; dislikes?: number; rating?: number };
        } catch {
          return null;
        } finally {
          clearTimeout(timer);
        }
      })();

      const watchPromise = (async () => {
        const controller = new AbortController();
        const timer = setTimeout(() => controller.abort(), 9000);
        try {
          const r = await fetch(`${INNERTUBE_ORIGIN}/watch?v=${videoId}`, {
            headers: {
              'User-Agent': DESKTOP_UA,
              'Accept-Language': 'en-US,en;q=0.9',
            },
            signal: controller.signal,
          });
          if (!r.ok) return null;
          const html = await r.text();
          const apiKey = html.match(/"INNERTUBE_API_KEY":"([^"]+)"/)?.[1] || '';
          const clientVersion =
            html.match(/"INNERTUBE_CLIENT_VERSION":"([^"]+)"/)?.[1] || '2.20250520.01.00';
          const initialData =
            extractEmbeddedJson(html, 'var ytInitialData') ||
            extractEmbeddedJson(html, 'ytInitialData');
          return { apiKey, clientVersion, initialData };
        } catch {
          return null;
        } finally {
          clearTimeout(timer);
        }
      })();

      const [ryd, watch] = await Promise.all([rydPromise, watchPromise]);

      const likes = typeof ryd?.likes === 'number' && Number.isFinite(ryd.likes) ? ryd.likes : 0;
      const dislikes =
        typeof ryd?.dislikes === 'number' && Number.isFinite(ryd.dislikes) ? ryd.dislikes : 0;

      const watchStats = { likeTitle: '', commentCountText: '' };
      const comments: Array<{
        id: string;
        author: string;
        avatarUrl: string;
        published: string;
        text: string;
        likes: string;
      }> = [];

      if (watch?.initialData) {
        findWatchStats(watch.initialData, watchStats);
        const token = findCommentToken(watch.initialData);
        if (token && watch.apiKey) {
          const controller = new AbortController();
          const timer = setTimeout(() => controller.abort(), 7000);
          try {
            const cRes = await fetch(
              `${INNERTUBE_ORIGIN}/youtubei/v1/next?key=${encodeURIComponent(watch.apiKey)}&prettyPrint=false`,
              {
                method: 'POST',
                headers: {
                  'Content-Type': 'application/json',
                  'User-Agent': DESKTOP_UA,
                  Origin: INNERTUBE_ORIGIN,
                  Referer: `${INNERTUBE_ORIGIN}/watch?v=${videoId}`,
                },
                body: JSON.stringify({
                  context: {
                    client: {
                      clientName: 'WEB',
                      clientVersion: watch.clientVersion,
                      hl: 'en',
                      gl: 'US',
                      platform: 'DESKTOP',
                    },
                  },
                  continuation: token,
                }),
                signal: controller.signal,
              }
            );
            if (cRes.ok) {
              const cJson = (await cRes.json()) as Record<string, unknown>;
              const mutations = (
                (
                  cJson.frameworkUpdates as Record<string, unknown> | undefined
                )?.entityBatchUpdate as Record<string, unknown> | undefined
              )?.mutations as Array<Record<string, unknown>> | undefined;

              if (Array.isArray(mutations)) {
                for (const m of mutations) {
                  if (comments.length >= 25) break;
                  const payload = (m.payload as Record<string, unknown> | undefined)
                    ?.commentEntityPayload as Record<string, unknown> | undefined;
                  if (!payload) continue;

                  const props = payload.properties as Record<string, unknown> | undefined;
                  const text =
                    typeof (props?.content as Record<string, unknown> | undefined)?.content ===
                    'string'
                      ? ((props?.content as Record<string, unknown>).content as string).trim()
                      : '';
                  if (!text) continue;

                  const authorObj = payload.author as Record<string, unknown> | undefined;
                  const toolbarObj = payload.toolbar as Record<string, unknown> | undefined;
                  const author =
                    typeof authorObj?.displayName === 'string' && authorObj.displayName.trim()
                      ? authorObj.displayName.trim()
                      : 'YouTube User';
                  const avatarUrl = normalizeHttpsUrl(authorObj?.avatarThumbnailUrl);
                  const published =
                    typeof props?.publishedTime === 'string' ? props.publishedTime : '';
                  const commentLikes =
                    typeof toolbarObj?.likeCountNotliked === 'string'
                      ? toolbarObj.likeCountNotliked.trim()
                      : '';
                  const id =
                    typeof props?.commentId === 'string'
                      ? props.commentId
                      : `c-${comments.length}`;

                  comments.push({
                    id,
                    author,
                    avatarUrl,
                    published,
                    text,
                    likes: commentLikes,
                  });
                }
              }
            }
          } catch {
            // Comments optional if YouTube rate-limits continuation
          } finally {
            clearTimeout(timer);
          }
        }
      }

      const likeText = likes > 0 ? formatCompactCount(likes) : watchStats.likeTitle || '0';
      const dislikeText = dislikes > 0 ? formatCompactCount(dislikes) : '0';
      const total = likes + dislikes;
      const likeRatio = total > 0 ? likes / total : 0.92;

      res.json({
        likes,
        dislikes,
        likeText,
        dislikeText,
        likeRatio,
        commentCountText:
          watchStats.commentCountText || (comments.length > 0 ? `${comments.length}+` : ''),
        comments,
      });
    } catch (err) {
      res.status(502).json({
        error: err instanceof Error ? err.message : 'Unable to load engagement data.',
        likes: 0,
        dislikes: 0,
        likeText: '0',
        dislikeText: '0',
        likeRatio: 0.92,
        commentCountText: '',
        comments: [],
      });
    }
  });

  app.get('/api/sponsorblock', async (req, res) => {
    const videoId = typeof req.query.videoId === 'string' ? req.query.videoId.trim() : '';
    if (!VIDEO_ID_REGEX.test(videoId)) {
      res.status(400).json({ error: 'Invalid YouTube videoId format.', segments: [] });
      return;
    }

    const allowedCategories = new Set(['sponsor', 'intro', 'outro', 'selfpromo', 'interaction']);
    const rawCats = typeof req.query.categories === 'string' ? req.query.categories : 'sponsor,intro,outro,selfpromo,interaction';
    const categories = rawCats
      .split(',')
      .map((c) => c.trim().toLowerCase())
      .filter((c) => allowedCategories.has(c));

    if (categories.length === 0) {
      res.json({ segments: [] });
      return;
    }

    const controller = new AbortController();
    const timer = setTimeout(() => controller.abort(), 4000);
    try {
      const encoded = encodeURIComponent(JSON.stringify(categories));
      const sbRes = await fetch(
        `https://sponsor.ajay.app/api/skipSegments?videoID=${encodeURIComponent(videoId)}&categories=${encoded}`,
        {
          headers: { 'User-Agent': DESKTOP_UA },
          signal: controller.signal,
        }
      );
      if (!sbRes.ok) {
        res.json({ segments: [] });
        return;
      }
      const items = (await sbRes.json()) as Array<{
        category?: string;
        segment?: [number, number];
      }>;
      const segments = Array.isArray(items)
        ? items
            .filter(
              (item) =>
                Array.isArray(item.segment) &&
                item.segment.length >= 2 &&
                Number.isFinite(item.segment[0]) &&
                Number.isFinite(item.segment[1]) &&
                item.segment[1] > item.segment[0] + 0.8
            )
            .map((item) => ({
              category: typeof item.category === 'string' ? item.category : 'sponsor',
              startSecs: Number(item.segment![0]),
              endSecs: Number(item.segment![1]),
            }))
            .sort((a, b) => a.startSecs - b.startSecs)
        : [];
      res.json({ segments });
    } catch {
      res.json({ segments: [] });
    } finally {
      clearTimeout(timer);
    }
  });

  app.get('/api/dearrow', async (req, res) => {
    const videoId = typeof req.query.videoId === 'string' ? req.query.videoId.trim() : '';
    if (!VIDEO_ID_REGEX.test(videoId)) {
      res.status(400).json({ error: 'Invalid YouTube videoId format.', title: null });
      return;
    }

    const controller = new AbortController();
    const timer = setTimeout(() => controller.abort(), 3000);
    try {
      const daRes = await fetch(
        `https://sponsor.ajay.app/api/branding?videoID=${encodeURIComponent(videoId)}`,
        {
          headers: { 'User-Agent': DESKTOP_UA },
          signal: controller.signal,
        }
      );
      if (!daRes.ok) {
        res.json({ title: null });
        return;
      }
      const data = (await daRes.json()) as {
        titles?: Array<{ title?: string; votes?: number; locked?: boolean; original?: boolean }>;
      };
      let cleanTitle: string | null = null;
      if (Array.isArray(data.titles)) {
        for (const item of data.titles) {
          const votes = typeof item.votes === 'number' ? item.votes : 0;
          const locked = Boolean(item.locked);
          const original = Boolean(item.original);
          if (!original && (locked || votes >= 0) && typeof item.title === 'string') {
            const cleaned = item.title.replace(/>/g, '').trim();
            if (cleaned) {
              cleanTitle = cleaned;
              break;
            }
          }
        }
      }
      res.json({ title: cleanTitle });
    } catch {
      res.json({ title: null });
    } finally {
      clearTimeout(timer);
    }
  });

  if (!IS_PROD) {
    const { createServer: createViteServer } = await import('vite');
    const vite = await createViteServer({
      server: { middlewareMode: true },
      appType: 'spa',
    });
    app.use(vite.middlewares);
  } else {
    const distDir = path.resolve(__dirname, 'dist');
    if (fs.existsSync(distDir)) {
      app.use(express.static(distDir));
      app.get('*', (_req, res) => {
        res.sendFile(path.join(distDir, 'index.html'));
      });
    }
  }

  app.listen(PORT, '0.0.0.0', () => {
    console.log(`WinTube server listening on http://0.0.0.0:${PORT}`);
  });
}

createServer().catch((err) => {
  console.error('Failed to start WinTube server:', err);
  process.exit(1);
});
