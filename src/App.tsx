import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { AnimatePresence, motion } from 'motion/react';
import { Clipboard, Download, ListPlus, Play, X } from 'lucide-react';
import { ChannelView } from './components/ChannelView';
import { CommandPalette } from './components/CommandPalette';
import { DiscoverView } from './components/DiscoverView';
import { DownloadsView } from './components/DownloadsView';
import { FloatingDock } from './components/FloatingDock';
import { FloatingPipWindow } from './components/FloatingPipWindow';
import { PlaylistPickerModal } from './components/PlaylistPickerModal';
import { PlaylistsView } from './components/PlaylistsView';
import { SearchView } from './components/SearchView';
import { SettingsView } from './components/SettingsView';
import { ShortcutsModal } from './components/ShortcutsModal';
import { VideoContextMenu } from './components/VideoContextMenu';
import { VideoPlayerView } from './components/VideoPlayerView';
import { applyThemeToDocument, DEFAULT_THEME_CONFIG } from './data/themes';
import {
  DEFAULT_APP_SETTINGS,
  type AppSettings,
  type AppView,
  type ChannelSubscription,
  type DownloadTask,
  type Playlist,
  type ThemeConfig,
  type ThemePresetId,
  type TimestampNote,
  type UpdateCheckState,
  type VideoItem,
  type WatchHistoryEntry,
} from './types';

const STORAGE_KEYS = {
  playlists: 'wintube_playlists_v1',
  downloads: 'wintube_downloads_v1',
  theme: 'wintube_theme_v1',
  history: 'wintube_watch_history_v1',
  settings: 'wintube_settings_v1',
  subscriptions: 'wintube_subscriptions_v1',
  searchHistory: 'wintube_search_history_v1',
  notes: 'wintube_notes_v1',
  queue: 'wintube_queue_v1',
};

const WATCH_LATER_ID = 'pl-watch-later';
const CURRENT_APP_VERSION = '0.1.0';

type SleepTimerState =
  | { mode: 'off' }
  | { mode: 'until'; deadlineMs: number }
  | { mode: 'end-of-video' };

function loadJson<T>(key: string, fallback: T): T {
  try {
    const raw = localStorage.getItem(key);
    if (!raw) return fallback;
    return JSON.parse(raw) as T;
  } catch {
    return fallback;
  }
}

function extractYoutubeVideoId(rawInput: string): string | null {
  const trimmed = rawInput.trim();
  if (!trimmed) return null;
  if (/^[a-zA-Z0-9_-]{11}$/.test(trimmed)) return trimmed;

  try {
    const withProto = /^https?:\/\//i.test(trimmed) ? trimmed : `https://${trimmed}`;
    const url = new URL(withProto);
    const host = url.hostname.toLowerCase();
    if (host.includes('youtu.be')) {
      const seg = url.pathname.split('/').filter(Boolean)[0];
      if (seg && /^[a-zA-Z0-9_-]{11}$/.test(seg)) return seg;
    }
    if (host.includes('youtube.com') || host.includes('youtube-nocookie.com')) {
      const v = url.searchParams.get('v');
      if (v && /^[a-zA-Z0-9_-]{11}$/.test(v)) return v;
      const parts = url.pathname.split('/').filter(Boolean);
      const markerIdx = parts.findIndex((p) =>
        ['shorts', 'live', 'embed', 'v'].includes(p.toLowerCase())
      );
      if (markerIdx !== -1 && parts[markerIdx + 1] && /^[a-zA-Z0-9_-]{11}$/.test(parts[markerIdx + 1])) {
        return parts[markerIdx + 1];
      }
    }
  } catch {
    // fallback regex below
  }

  const m = trimmed.match(/(?:v=|youtu\.be\/|shorts\/|live\/|embed\/)([a-zA-Z0-9_-]{11})/);
  return m ? m[1] : null;
}

function sanitizeFileSegment(raw: string): string {
  return raw
    .replace(/[\\/:*?"<>|]+/g, ' ')
    .replace(/\s+/g, ' ')
    .trim();
}

function formatDownloadFilename(template: string, video: VideoItem, quality: string): string {
  const safeTemplate = template.trim() || '{channel} - {title} [{quality}]';
  const rendered = safeTemplate
    .replace(/\{channel\}/gi, sanitizeFileSegment(video.channel || 'YouTube'))
    .replace(/\{title\}/gi, sanitizeFileSegment(video.title || video.id))
    .replace(/\{quality\}/gi, sanitizeFileSegment(quality || '1080p'));
  const cleaned = sanitizeFileSegment(rendered).slice(0, 120);
  return cleaned || sanitizeFileSegment(video.title || video.id).slice(0, 60) || video.id;
}

function parseCsvLine(line: string): string[] {
  const result: string[] = [];
  let current = '';
  let inQuotes = false;
  for (let i = 0; i < line.length; i += 1) {
    const ch = line[i];
    if (ch === '"') {
      if (inQuotes && line[i + 1] === '"') {
        current += '"';
        i += 1;
      } else {
        inQuotes = !inQuotes;
      }
    } else if (ch === ',' && !inQuotes) {
      result.push(current.trim());
      current = '';
    } else {
      current += ch;
    }
  }
  result.push(current.trim());
  return result;
}

function parseSubscriptionsImport(rawText: string, fileName: string): ChannelSubscription[] {
  const trimmed = rawText.trim();
  if (!trimmed) return [];
  const now = Date.now();
  const isLikelyJson = fileName.toLowerCase().endsWith('.json') || trimmed.startsWith('{') || trimmed.startsWith('[');

  if (isLikelyJson) {
    const parsed = JSON.parse(trimmed) as unknown;
    const rawList: unknown[] = Array.isArray(parsed)
      ? parsed
      : parsed && typeof parsed === 'object' && Array.isArray((parsed as { subscriptions?: unknown[] }).subscriptions)
        ? (parsed as { subscriptions: unknown[] }).subscriptions
        : [];
    const results: ChannelSubscription[] = [];
    for (const entry of rawList) {
      if (typeof entry === 'string') {
        const name = entry.trim();
        if (name) {
          results.push({ key: name, id: name, name, subscribedAt: now });
        }
      } else if (entry && typeof entry === 'object') {
        const rec = entry as Record<string, unknown>;
        const name = String(rec.name ?? rec.title ?? rec.channelTitle ?? '').trim();
        const url = String(rec.url ?? '').trim();
        const idFromUrl = url.match(/channel\/(UC[a-zA-Z0-9_-]{20,})/)?.[1] ?? '';
        const id = String(rec.id ?? rec.channelId ?? idFromUrl ?? name).trim();
        const key = String(rec.key ?? id ?? name).trim();
        if (name || key) {
          results.push({
            key: key || name,
            id: id || key || name,
            name: name || key,
            handle: typeof rec.handle === 'string' ? rec.handle : undefined,
            subscribers: typeof rec.subscribers === 'string' ? rec.subscribers : undefined,
            avatarUrl: typeof rec.avatarUrl === 'string' ? rec.avatarUrl : undefined,
            subscribedAt: typeof rec.subscribedAt === 'number' ? rec.subscribedAt : now,
          });
        }
      }
    }
    return results;
  }

  // Google Takeout CSV: Channel Id,Channel Url,Channel Title
  const lines = trimmed.split(/\r?\n/).filter((l) => l.trim().length > 0);
  if (lines.length === 0) return [];
  const header = parseCsvLine(lines[0]).map((h) => h.toLowerCase());
  const idIdx = header.findIndex((h) => h.includes('channel id') || h === 'id');
  const titleIdx = header.findIndex((h) => h.includes('title') || h.includes('name'));
  const startRow = idIdx !== -1 || titleIdx !== -1 ? 1 : 0;

  const out: ChannelSubscription[] = [];
  for (let i = startRow; i < lines.length; i += 1) {
    const cols = parseCsvLine(lines[i]);
    const id = (idIdx !== -1 ? cols[idIdx] : cols[0])?.trim() || '';
    const title = (titleIdx !== -1 ? cols[titleIdx] : cols[2] ?? cols[1] ?? cols[0])?.trim() || '';
    if (!title && !id) continue;
    out.push({
      key: id || title,
      id: id || title,
      name: title || id,
      subscribedAt: now,
    });
  }
  return out;
}

function compareSemver(a: string, b: string): number {
  const pa = a.replace(/^v/i, '').split('.').map((n) => parseInt(n, 10) || 0);
  const pb = b.replace(/^v/i, '').split('.').map((n) => parseInt(n, 10) || 0);
  const len = Math.max(pa.length, pb.length, 3);
  for (let i = 0; i < len; i += 1) {
    const da = pa[i] ?? 0;
    const db = pb[i] ?? 0;
    if (da > db) return 1;
    if (da < db) return -1;
  }
  return 0;
}

export default function App() {
  const [activeView, setActiveView] = useState<AppView>('home');
  const [searchQuery, setSearchQuery] = useState('');
  const [offlineMode, setOfflineMode] = useState(false);

  // Live YouTube Home Feed + Subscriptions + Local History
  const [topic, setTopic] = useState('for-you');
  const [homeVideos, setHomeVideos] = useState<VideoItem[]>([]);
  const [loadingHome, setLoadingHome] = useState(true);
  const [homeError, setHomeError] = useState<string | null>(null);

  const [themeConfig, setThemeConfig] = useState<ThemeConfig>(() =>
    loadJson<ThemeConfig>(STORAGE_KEYS.theme, DEFAULT_THEME_CONFIG)
  );
  const [appSettings, setAppSettings] = useState<AppSettings>(() => ({
    ...DEFAULT_APP_SETTINGS,
    ...loadJson<Partial<AppSettings>>(STORAGE_KEYS.settings, {}),
  }));
  const [playlists, setPlaylists] = useState<Playlist[]>(() =>
    loadJson<Playlist[]>(STORAGE_KEYS.playlists, [])
  );
  const [downloads, setDownloads] = useState<DownloadTask[]>(() =>
    loadJson<DownloadTask[]>(STORAGE_KEYS.downloads, [])
  );
  const [watchHistory, setWatchHistory] = useState<WatchHistoryEntry[]>(() =>
    loadJson<WatchHistoryEntry[]>(STORAGE_KEYS.history, [])
  );
  const [subscriptions, setSubscriptions] = useState<ChannelSubscription[]>(() =>
    loadJson<ChannelSubscription[]>(STORAGE_KEYS.subscriptions, [])
  );
  const [searchHistory, setSearchHistory] = useState<string[]>(() =>
    loadJson<string[]>(STORAGE_KEYS.searchHistory, [])
  );
  const [notes, setNotes] = useState<TimestampNote[]>(() =>
    loadJson<TimestampNote[]>(STORAGE_KEYS.notes, [])
  );
  const [knownVideos, setKnownVideos] = useState<VideoItem[]>([]);

  // Player & PiP & Queue State
  const [activeVideo, setActiveVideo] = useState<VideoItem | null>(null);
  const [playerMode, setPlayerMode] = useState<'hidden' | 'cinema' | 'pip'>('hidden');
  const [isPlaying, setIsPlaying] = useState(false);
  const [isMuted, setIsMuted] = useState(false);
  const [playbackRate, setPlaybackRate] = useState(1);
  const [currentTime, setCurrentTime] = useState(0);
  const [relatedQueue, setRelatedQueue] = useState<VideoItem[]>([]);
  const [explicitQueue, setExplicitQueue] = useState<VideoItem[]>(() =>
    appSettings.persistQueueEnabled ? loadJson<VideoItem[]>(STORAGE_KEYS.queue, []) : []
  );
  const [playHistoryStack, setPlayHistoryStack] = useState<VideoItem[]>([]);

  // Sleep Timer State
  const [sleepTimer, setSleepTimer] = useState<SleepTimerState>({ mode: 'off' });
  const [sleepNowMs, setSleepNowMs] = useState(() => Date.now());

  const [activeChannelName, setActiveChannelName] = useState<string | null>(null);
  const [settingsStatus, setSettingsStatus] = useState<string | null>(null);

  // Modals, Context Menu, Command Palette, Clipboard Prompt & Update Checker
  const [dockFolded, setDockFolded] = useState(false);
  const [playlistModalVideo, setPlaylistModalVideo] = useState<VideoItem | null>(null);
  const [pasteModalOpen, setPasteModalOpen] = useState(false);
  const [pasteModalText, setPasteModalText] = useState('');
  const [showShortcuts, setShowShortcuts] = useState(false);
  const [commandPaletteOpen, setCommandPaletteOpen] = useState(false);
  const [contextMenu, setContextMenu] = useState<{ video: VideoItem; x: number; y: number } | null>(null);
  const [clipboardPrompt, setClipboardPrompt] = useState<{ videoId: string; url: string } | null>(null);
  const lastPromptedVideoIdRef = useRef<string | null>(null);
  const [updateState, setUpdateState] = useState<UpdateCheckState>({
    status: 'idle',
    currentVersion: CURRENT_APP_VERSION,
  });
  const [toast, setToast] = useState<string | null>(null);
  const watchHistoryRef = useRef(watchHistory);
  watchHistoryRef.current = watchHistory;
  const activeVideoRef = useRef(activeVideo);
  activeVideoRef.current = activeVideo;
  const subscriptionsRef = useRef(subscriptions);
  subscriptionsRef.current = subscriptions;
  const playlistsRef = useRef(playlists);
  playlistsRef.current = playlists;
  const explicitQueueRef = useRef(explicitQueue);
  explicitQueueRef.current = explicitQueue;
  const hasDownloadWork = useMemo(
    () => downloads.some((d) => d.status === 'downloading' || d.status === 'queued'),
    [downloads]
  );

  useEffect(() => {
    let lastY = window.scrollY;
    const onScroll = () => {
      const currentY = window.scrollY;
      const delta = currentY - lastY;
      if (delta > 6 && currentY > 48) {
        setDockFolded(true);
      } else if (delta < -6 || currentY < 24) {
        setDockFolded(false);
      }
      lastY = currentY;
    };
    window.addEventListener('scroll', onScroll, { passive: true });
    return () => window.removeEventListener('scroll', onScroll);
  }, []);

  const showToast = useCallback((message: string) => setToast(message), []);

  useEffect(() => {
    if (!toast) return;
    const t = setTimeout(() => setToast(null), 2600);
    return () => clearTimeout(t);
  }, [toast]);

  // Persist local collections & settings
  useEffect(() => {
    applyThemeToDocument(themeConfig);
    try {
      localStorage.setItem(STORAGE_KEYS.theme, JSON.stringify(themeConfig));
    } catch {
      // ignore
    }
  }, [themeConfig]);

  useEffect(() => {
    try {
      localStorage.setItem(STORAGE_KEYS.settings, JSON.stringify(appSettings));
    } catch {
      // ignore
    }
  }, [appSettings]);

  useEffect(() => {
    try {
      localStorage.setItem(STORAGE_KEYS.playlists, JSON.stringify(playlists));
    } catch {
      // ignore
    }
  }, [playlists]);

  useEffect(() => {
    try {
      localStorage.setItem(STORAGE_KEYS.downloads, JSON.stringify(downloads));
    } catch {
      // ignore
    }
  }, [downloads]);

  useEffect(() => {
    try {
      localStorage.setItem(STORAGE_KEYS.history, JSON.stringify(watchHistory));
    } catch {
      // ignore
    }
  }, [watchHistory]);

  useEffect(() => {
    try {
      localStorage.setItem(STORAGE_KEYS.subscriptions, JSON.stringify(subscriptions));
    } catch {
      // ignore
    }
  }, [subscriptions]);

  useEffect(() => {
    try {
      localStorage.setItem(STORAGE_KEYS.searchHistory, JSON.stringify(searchHistory));
    } catch {
      // ignore
    }
  }, [searchHistory]);

  useEffect(() => {
    try {
      localStorage.setItem(STORAGE_KEYS.notes, JSON.stringify(notes));
    } catch {
      // ignore
    }
  }, [notes]);

  useEffect(() => {
    try {
      if (appSettings.persistQueueEnabled) {
        localStorage.setItem(STORAGE_KEYS.queue, JSON.stringify(explicitQueue));
      } else {
        localStorage.removeItem(STORAGE_KEYS.queue);
      }
    } catch {
      // ignore
    }
  }, [explicitQueue, appSettings.persistQueueEnabled]);

  // Auto-Pause on Tab Hide or Audio Output Change
  useEffect(() => {
    if (!appSettings.autoPauseHiddenEnabled) return;
    const onVisibility = () => {
      if (document.hidden) {
        setIsPlaying(false);
      }
    };
    const onDeviceChange = () => {
      setIsPlaying((prev) => {
        if (prev) showToast('Audio device changed — playback paused');
        return false;
      });
    };
    document.addEventListener('visibilitychange', onVisibility);
    const md = typeof navigator !== 'undefined' ? navigator.mediaDevices : undefined;
    md?.addEventListener?.('devicechange', onDeviceChange);
    return () => {
      document.removeEventListener('visibilitychange', onVisibility);
      md?.removeEventListener?.('devicechange', onDeviceChange);
    };
  }, [appSettings.autoPauseHiddenEnabled, showToast]);

  // Optional Clipboard Link Watcher on window focus
  useEffect(() => {
    if (!appSettings.clipboardWatcherEnabled) {
      setClipboardPrompt(null);
      return;
    }
    const onFocus = async () => {
      try {
        const text = await navigator.clipboard.readText();
        const videoId = extractYoutubeVideoId(text || '');
        if (videoId && videoId !== lastPromptedVideoIdRef.current) {
          lastPromptedVideoIdRef.current = videoId;
          setClipboardPrompt({
            videoId,
            url: `https://www.youtube.com/watch?v=${videoId}`,
          });
        }
      } catch {
        // Clipboard permission denied or unavailable
      }
    };
    window.addEventListener('focus', onFocus);
    return () => window.removeEventListener('focus', onFocus);
  }, [appSettings.clipboardWatcherEnabled]);

  // Sleep Timer countdown ticker
  useEffect(() => {
    if (sleepTimer.mode !== 'until') return;
    const tick = window.setInterval(() => {
      const now = Date.now();
      setSleepNowMs(now);
      if (now >= sleepTimer.deadlineMs) {
        setSleepTimer({ mode: 'off' });
        setIsPlaying(false);
        showToast('Sleep timer expired — playback paused');
      }
    }, 1000);
    return () => window.clearInterval(tick);
  }, [sleepTimer, showToast]);

  const sleepTimerLabel = useMemo(() => {
    if (sleepTimer.mode === 'end-of-video') return 'End of Video';
    if (sleepTimer.mode === 'until') {
      const rem = Math.max(0, Math.ceil((sleepTimer.deadlineMs - sleepNowMs) / 1000));
      const m = Math.floor(rem / 60);
      const s = rem % 60;
      return `${m}:${String(s).padStart(2, '0')}`;
    }
    return '';
  }, [sleepTimer, sleepNowMs]);

  const setSleepTimerMinutes = useCallback(
    (mins: number) => {
      if (mins === 0) {
        setSleepTimer({ mode: 'off' });
        setSettingsStatus('Sleep timer turned off.');
      } else if (mins < 0) {
        setSleepTimer({ mode: 'end-of-video' });
        setSettingsStatus('Sleep timer set to pause at the end of this video.');
      } else {
        setSleepNowMs(Date.now());
        setSleepTimer({ mode: 'until', deadlineMs: Date.now() + mins * 60_000 });
        setSettingsStatus(`Sleep timer set for ${mins} minutes.`);
      }
    },
    []
  );

  const cycleSleepTimer = useCallback(() => {
    if (sleepTimer.mode === 'off') {
      setSleepTimerMinutes(15);
      showToast('Sleep Timer: 15 min');
    } else if (sleepTimer.mode === 'until') {
      const remMins = (sleepTimer.deadlineMs - Date.now()) / 60_000;
      if (remMins <= 16) {
        setSleepTimerMinutes(30);
        showToast('Sleep Timer: 30 min');
      } else if (remMins <= 31) {
        setSleepTimerMinutes(60);
        showToast('Sleep Timer: 60 min');
      } else {
        setSleepTimerMinutes(-1);
        showToast('Sleep Timer: End of Video');
      }
    } else {
      setSleepTimerMinutes(0);
      showToast('Sleep Timer: Off');
    }
  }, [sleepTimer, setSleepTimerMinutes, showToast]);

  const registerVideos = useCallback((items: VideoItem[]) => {
    if (items.length === 0) return;
    setKnownVideos((prev) => {
      const map = new Map(prev.map((v) => [v.id, v]));
      for (const item of items) map.set(item.id, item);
      return Array.from(map.values());
    });
  }, []);

  const fetchHomeFeed = useCallback(
    async (
      selectedTopic: string,
      historySnapshot: WatchHistoryEntry[],
      subsSnapshot: ChannelSubscription[]
    ) => {
      setLoadingHome(true);
      setHomeError(null);
      try {
        if (selectedTopic === 'history') {
          const histVideos: VideoItem[] = historySnapshot.map((h) =>
            h.video ?? {
              id: h.videoId,
              title: h.title,
              channel: h.channel,
              duration: '',
              durationSeconds: 0,
              views: `${h.watchCount}× watched`,
              publishedText: '',
              thumbnailUrl: `https://i.ytimg.com/vi/${h.videoId}/hqdefault.jpg`,
              description: '',
            }
          );
          setHomeVideos(histVideos);
          registerVideos(histVideos);
          return;
        }

        if (selectedTopic === 'subscriptions') {
          if (subsSnapshot.length === 0) {
            setHomeVideos([]);
            return;
          }
          const responses = await Promise.all(
            subsSnapshot.slice(0, 6).map((sub) =>
              fetch(`/api/innertube/channel?q=${encodeURIComponent(sub.name)}`)
                .then((r) => (r.ok ? r.json() : null))
                .catch(() => null)
            )
          );
          const merged: VideoItem[] = [];
          const seenIds = new Set<string>();
          for (const data of responses) {
            const list: VideoItem[] = Array.isArray(data?.videos) ? data.videos : [];
            for (const v of list.slice(0, 6)) {
              if (!seenIds.has(v.id)) {
                seenIds.add(v.id);
                merged.push(v);
              }
            }
          }
          setHomeVideos(merged);
          registerVideos(merged);
          return;
        }

        if (selectedTopic === 'for-you' && historySnapshot.length > 0) {
          const channelCounts: Record<string, number> = {};
          for (const h of historySnapshot) {
            if (h.channel) {
              channelCounts[h.channel] = (channelCounts[h.channel] || 0) + h.watchCount;
            }
          }
          const recRes = await fetch('/api/innertube/recommendations', {
            method: 'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({
              seedIds: historySnapshot.slice(0, 3).map((h) => h.videoId),
              watchedIds: historySnapshot.slice(0, 40).map((h) => h.videoId),
              channels: channelCounts,
            }),
          });
          if (recRes.ok) {
            const recData = await recRes.json();
            const recList: VideoItem[] = Array.isArray(recData.videos) ? recData.videos : [];
            if (recList.length > 0) {
              setHomeVideos(recList);
              registerVideos(recList);
              return;
            }
          }
        }

        const browseTopic = selectedTopic === 'for-you' ? 'all' : selectedTopic;
        const res = await fetch(
          `/api/innertube/browse?topic=${encodeURIComponent(browseTopic)}`
        );
        const data = await res.json();
        if (!res.ok) throw new Error(data.error || 'Could not load YouTube feed.');
        const list: VideoItem[] = Array.isArray(data.videos) ? data.videos : [];
        setHomeVideos(list);
        registerVideos(list);
      } catch (err) {
        setHomeError(
          err instanceof Error ? err.message : 'Unable to reach YouTube right now.'
        );
      } finally {
        setLoadingHome(false);
      }
    },
    [registerVideos]
  );

  useEffect(() => {
    if (!offlineMode) {
      void fetchHomeFeed(topic, watchHistory, subscriptions);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [topic, offlineMode, subscriptions.length]);

  useEffect(() => {
    if (!hasDownloadWork) return;

    const timer = setInterval(() => {
      setDownloads((prev) => {
        const maxSlots = appSettings.downloadLimitsEnabled
          ? Math.max(1, appSettings.maxConcurrentDownloads)
          : prev.length || 1;
        let activeCount = prev.filter((d) => d.status === 'downloading').length;

        const promoted = prev.map((item) => {
          if (item.status === 'queued' && activeCount < maxSlots) {
            activeCount += 1;
            return { ...item, status: 'downloading' as const };
          }
          return item;
        });

        const runningCount = Math.max(1, promoted.filter((d) => d.status === 'downloading').length);
        const capMbps =
          appSettings.downloadLimitsEnabled && appSettings.bandwidthCapMbps > 0
            ? appSettings.bandwidthCapMbps
            : 0;
        const perTaskCapMbPerTick = capMbps > 0 ? (capMbps * 0.5) / runningCount : 0;

        return promoted.map((item) => {
          if (item.status !== 'downloading') return item;
          const naturalStep = 12 + Math.random() * 6;
          const stepMb = perTaskCapMbPerTick > 0 ? Math.min(naturalStep, perTaskCapMbPerTick) : naturalStep;
          const nextMb = Math.min(item.totalMb, item.downloadedMb + stepMb);
          const nextPct = Math.min(100, (nextMb / item.totalMb) * 100);
          if (nextPct >= 100) {
            return {
              ...item,
              downloadedMb: item.totalMb,
              progress: 100,
              speedMbps: 0,
              status: 'completed',
            };
          }
          return {
            ...item,
            downloadedMb: nextMb,
            progress: nextPct,
            speedMbps: stepMb * 2,
          };
        });
      });
    }, 500);
    return () => clearInterval(timer);
  }, [hasDownloadWork, appSettings.downloadLimitsEnabled, appSettings.maxConcurrentDownloads, appSettings.bandwidthCapMbps]);

  useEffect(() => {
    if (!isPlaying || !activeVideo || playerMode === 'hidden') return;
    if (!offlineMode && playerMode === 'cinema') return; // YouTube iframe reports accurate time in cinema mode
    const timer = setInterval(() => {
      setCurrentTime((prev) => {
        const limit = Math.max(60, activeVideo.durationSeconds || 600);
        return prev + playbackRate >= limit ? 0 : prev + playbackRate;
      });
    }, 1000);
    return () => clearInterval(timer);
  }, [isPlaying, activeVideo, playerMode, playbackRate, offlineMode]);

  const videoLookup = useMemo(() => {
    const map = new Map<string, VideoItem>();
    for (const v of knownVideos) map.set(v.id, v);
    for (const v of homeVideos) map.set(v.id, v);
    for (const d of downloads) map.set(d.video.id, d.video);
    for (const h of watchHistory) {
      if (h.video) map.set(h.video.id, h.video);
    }
    return map;
  }, [knownVideos, homeVideos, downloads, watchHistory]);

  const offlineVideos = useMemo(
    () => downloads.filter((d) => d.status === 'completed').map((d) => d.video),
    [downloads]
  );

  const activeDownloadCount = useMemo(
    () => downloads.filter((d) => d.status === 'downloading' || d.status === 'queued').length,
    [downloads]
  );

  const watchLaterIds = useMemo(() => {
    const pl = playlists.find((p) => p.id === WATCH_LATER_ID);
    return new Set(pl ? pl.videoIds : []);
  }, [playlists]);

  const watchedIdSet = useMemo(
    () => new Set(watchHistory.map((h) => h.videoId)),
    [watchHistory]
  );

  const filterVideo = useCallback(
    (video: VideoItem, ignoreHideWatched = false): boolean => {
      if (appSettings.channelFilterEnabled) {
        const ch = (video.channel || '').trim().toLowerCase();
        if (ch && appSettings.mutedChannels.some((m) => m.trim().toLowerCase() === ch)) {
          return false;
        }
        const titleLower = (video.title || '').toLowerCase();
        if (
          appSettings.filteredKeywords.some((kw) => {
            const cleaned = kw.trim().toLowerCase();
            return cleaned.length > 0 && titleLower.includes(cleaned);
          })
        ) {
          return false;
        }
      }
      if (!ignoreHideWatched && appSettings.hideWatchedEnabled && watchedIdSet.has(video.id)) {
        return false;
      }
      return true;
    },
    [
      appSettings.channelFilterEnabled,
      appSettings.mutedChannels,
      appSettings.filteredKeywords,
      appSettings.hideWatchedEnabled,
      watchedIdSet,
    ]
  );

  const visibleHomeVideos = useMemo(() => {
    if (topic === 'history') return homeVideos;
    return homeVideos.filter((v) => filterVideo(v));
  }, [homeVideos, topic, filterVideo]);

  const hiddenHomeCount = useMemo(() => {
    if (topic === 'history') return 0;
    return Math.max(0, homeVideos.length - visibleHomeVideos.length);
  }, [homeVideos.length, visibleHomeVideos.length, topic]);

  const activeVideoNotes = useMemo(
    () => (activeVideo ? notes.filter((n) => n.videoId === activeVideo.id) : []),
    [notes, activeVideo]
  );

  const isSubscribed = useCallback(
    (channelKey: string) => {
      const target = channelKey.trim().toLowerCase();
      if (!target) return false;
      return subscriptions.some(
        (s) =>
          s.key.toLowerCase() === target ||
          s.id.toLowerCase() === target ||
          s.name.toLowerCase() === target
      );
    },
    [subscriptions]
  );

  const handleToggleSubscribe = useCallback(
    (channel: {
      id: string;
      name: string;
      handle?: string;
      subscribers?: string;
      avatarUrl?: string;
    }) => {
      const nameClean = channel.name.trim();
      const key = (channel.id || nameClean).trim();
      if (!key) return;
      const exists = subscriptionsRef.current.some(
        (s) =>
          s.key.toLowerCase() === key.toLowerCase() ||
          s.name.toLowerCase() === nameClean.toLowerCase()
      );
      if (exists) {
        setSubscriptions((prev) =>
          prev.filter(
            (s) =>
              s.key.toLowerCase() !== key.toLowerCase() &&
              s.name.toLowerCase() !== nameClean.toLowerCase()
          )
        );
        showToast(`Unsubscribed from ${nameClean || key}`);
      } else {
        setSubscriptions((prev) => [
          {
            key,
            id: channel.id,
            name: nameClean || key,
            handle: channel.handle,
            subscribers: channel.subscribers,
            avatarUrl: channel.avatarUrl,
            subscribedAt: Date.now(),
          },
          ...prev,
        ]);
        showToast(`Subscribed locally to ${nameClean || key}`);
      }
    },
    [showToast]
  );

  const handlePlayVideo = useCallback(
    (video: VideoItem, customQueue?: VideoItem[]) => {
      registerVideos([video]);
      const prevActive = activeVideoRef.current;
      if (prevActive && prevActive.id !== video.id) {
        setPlayHistoryStack((stack) =>
          [prevActive, ...stack.filter((s) => s.id !== prevActive.id)].slice(0, 20)
        );
      }
      setActiveVideo(video);

      // Match native Rust resume rules: >= 5s and < 94% of video duration
      const histEntry = watchHistoryRef.current.find((h) => h.videoId === video.id);
      const savedSec = histEntry?.resumeSecs ?? 0;
      const dur = video.durationSeconds || 0;
      const startSec =
        appSettings.resumePlayback && savedSec >= 5 && (dur <= 15 || savedSec < dur * 0.94)
          ? savedSec
          : 0;

      setCurrentTime(startSec);
      setIsPlaying(true);
      setPlayerMode('cinema');
      setRelatedQueue(customQueue && customQueue.length > 0 ? customQueue : homeVideos);

      if (appSettings.historyEnabled) {
        setWatchHistory((prev) => {
          const existing = prev.find((h) => h.videoId === video.id);
          const updated: WatchHistoryEntry = {
            videoId: video.id,
            title: video.title,
            channel: video.channel,
            watchCount: existing ? existing.watchCount + 1 : 1,
            lastWatchedAt: Date.now(),
            resumeSecs: startSec,
            video,
          };
          return [updated, ...prev.filter((h) => h.videoId !== video.id)].slice(0, 40);
        });
      }

      if (!offlineMode && (!customQueue || customQueue === homeVideos)) {
        void fetch('/api/innertube/recommendations', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({
            seedIds: [video.id],
            watchedIds: [video.id],
            channels: video.channel ? { [video.channel]: 2 } : {},
          }),
        })
          .then((r) => (r.ok ? r.json() : null))
          .then((data) => {
            if (data && Array.isArray(data.videos) && data.videos.length > 0) {
              setRelatedQueue(data.videos as VideoItem[]);
              registerVideos(data.videos as VideoItem[]);
            }
          })
          .catch(() => {});
      }
    },
    [registerVideos, homeVideos, offlineMode, appSettings.resumePlayback, appSettings.historyEnabled]
  );

  const handleReportTime = useCallback(
    (sec: number) => {
      setCurrentTime(sec);
      if (!activeVideo || !appSettings.resumePlayback || !appSettings.historyEnabled) return;
      const rounded = Math.floor(sec);
      const dur = activeVideo.durationSeconds || 0;
      // Match native Rust: clear saved resume position once >= 95% complete
      const shouldClear = dur > 15 && rounded / dur >= 0.95;
      if (!shouldClear && rounded < 5) return;
      const targetResume = shouldClear ? 0 : rounded;
      setWatchHistory((prev) => {
        const idx = prev.findIndex((h) => h.videoId === activeVideo.id);
        if (idx === -1) return prev;
        const curr = prev[idx].resumeSecs || 0;
        if (shouldClear ? curr === 0 : Math.abs(curr - targetResume) < 3) return prev;
        const copy = [...prev];
        copy[idx] = { ...copy[idx], resumeSecs: targetResume };
        return copy;
      });
    },
    [activeVideo, appSettings.resumePlayback, appSettings.historyEnabled]
  );

  const handleAddToQueue = useCallback(
    (video: VideoItem) => {
      registerVideos([video]);
      if (explicitQueueRef.current.some((q) => q.id === video.id)) {
        showToast(`"${video.title}" is already in Queue`);
        return;
      }
      setExplicitQueue((prev) =>
        prev.some((q) => q.id === video.id) ? prev : [...prev, video]
      );
      showToast(`Added "${video.title}" to Queue`);
    },
    [registerVideos, showToast]
  );

  const handlePlayNextInQueue = useCallback(() => {
    if (explicitQueue.length > 0) {
      const [next, ...rest] = explicitQueue;
      setExplicitQueue(rest);
      handlePlayVideo(next);
      return;
    }
    const nextRelated = relatedQueue.find((v) => v.id !== activeVideo?.id);
    if (nextRelated) {
      handlePlayVideo(nextRelated);
    }
  }, [explicitQueue, relatedQueue, activeVideo, handlePlayVideo]);

  const handlePlayPrevTrack = useCallback(() => {
    if (playHistoryStack.length > 0) {
      const [prevVid, ...rest] = playHistoryStack;
      setPlayHistoryStack(rest);
      handlePlayVideo(prevVid);
    }
  }, [playHistoryStack, handlePlayVideo]);

  const handleToggleWatchLater = useCallback(
    (video: VideoItem) => {
      registerVideos([video]);
      const existing = playlistsRef.current.find((p) => p.id === WATCH_LATER_ID);
      if (!existing) {
        setPlaylists((prev) => [
          {
            id: WATCH_LATER_ID,
            name: 'Watch Later',
            description: 'Saved for later viewing',
            createdAt: new Date().toISOString().slice(0, 10),
            videoIds: [video.id],
          },
          ...prev,
        ]);
        showToast(`Saved "${video.title}" to Watch Later`);
        return;
      }
      const alreadySaved = existing.videoIds.includes(video.id);
      setPlaylists((prev) =>
        prev.map((p) =>
          p.id === WATCH_LATER_ID
            ? {
                ...p,
                videoIds: alreadySaved
                  ? p.videoIds.filter((id) => id !== video.id)
                  : [video.id, ...p.videoIds],
              }
            : p
        )
      );
      showToast(
        alreadySaved
          ? `Removed "${video.title}" from Watch Later`
          : `Saved "${video.title}" to Watch Later`
      );
    },
    [registerVideos, showToast]
  );

  const handleMuteChannel = useCallback(
    (channelName: string) => {
      const cleaned = channelName.trim();
      if (!cleaned) return;
      setAppSettings((prev) => {
        if (prev.mutedChannels.some((m) => m.toLowerCase() === cleaned.toLowerCase())) {
          return prev;
        }
        return {
          ...prev,
          channelFilterEnabled: true,
          mutedChannels: [...prev.mutedChannels, cleaned],
        };
      });
      showToast(`Muted channel "${cleaned}"`);
    },
    [showToast]
  );

  const handleCopyLink = useCallback(
    (video: VideoItem) => {
      const url = `https://www.youtube.com/watch?v=${video.id}`;
      navigator.clipboard?.writeText(url).catch(() => {});
      showToast('Copied YouTube link to clipboard');
    },
    [showToast]
  );

  const handlePlayInPip = useCallback(
    (video: VideoItem) => {
      registerVideos([video]);
      const histEntry = watchHistoryRef.current.find((h) => h.videoId === video.id);
      const savedSec = histEntry?.resumeSecs ?? 0;
      const dur = video.durationSeconds || 0;
      const startSec =
        appSettings.resumePlayback && savedSec >= 5 && (dur <= 15 || savedSec < dur * 0.94)
          ? savedSec
          : 0;
      setActiveVideo(video);
      setCurrentTime(startSec);
      setIsPlaying(true);
      setPlayerMode('pip');
      if (appSettings.historyEnabled) {
        setWatchHistory((prev) => {
          const existing = prev.find((h) => h.videoId === video.id);
          const updated: WatchHistoryEntry = {
            videoId: video.id,
            title: video.title,
            channel: video.channel,
            watchCount: existing ? existing.watchCount + 1 : 1,
            lastWatchedAt: Date.now(),
            resumeSecs: startSec,
            video,
          };
          return [updated, ...prev.filter((h) => h.videoId !== video.id)].slice(0, 40);
        });
      }
      showToast(`Playing "${video.title}" in PiP`);
    },
    [registerVideos, showToast, appSettings.resumePlayback, appSettings.historyEnabled]
  );

  const handleAddNote = useCallback(
    (videoId: string, seconds: number, label: string) => {
      const trimmed = label.trim();
      if (!videoId || !trimmed) return;
      const entry: TimestampNote = {
        id: `note-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
        videoId,
        seconds: Math.max(0, Math.floor(seconds)),
        label: trimmed,
        createdAt: Date.now(),
      };
      setNotes((prev) => [...prev, entry]);
      showToast('Saved timestamp note');
    },
    [showToast]
  );

  const handleDeleteNote = useCallback((noteId: string) => {
    setNotes((prev) => prev.filter((n) => n.id !== noteId));
  }, []);

  const handleEnqueueDownload = useCallback(
    (video: VideoItem, qualityArg?: string) => {
      registerVideos([video]);
      const quality =
        qualityArg || (appSettings.smartNamingEnabled ? appSettings.defaultDownloadQuality : '1080p');
      const existing = downloads.find((d) => d.video.id === video.id);
      if (existing) {
        showToast(
          existing.status === 'completed'
            ? 'Already saved offline.'
            : existing.status === 'queued'
              ? 'Already queued for download.'
              : 'Already downloading.'
        );
        return;
      }
      const lower = quality.toLowerCase();
      const isAudio = lower.includes('audio') || lower.includes('m4a') || lower.includes('opus');
      const mins = Math.max(1.5, (video.durationSeconds || 300) / 60);
      const mbPerMin =
        lower.includes('2160') || lower.includes('4k')
          ? 52
          : lower.includes('1080')
            ? 21
            : lower.includes('720')
              ? 11.5
              : lower.includes('480')
                ? 5.8
                : lower.includes('360')
                  ? 3.4
                  : 1.2;
      const totalMb = Math.max(4, Math.round(mins * mbPerMin));
      const safeFile = appSettings.smartNamingEnabled
        ? formatDownloadFilename(appSettings.filenameTemplate, video, quality)
        : video.title.replace(/[^a-zA-Z0-9]+/g, '_').slice(0, 40);
      const baseDir = appSettings.downloadDir.replace(/[\\/]+$/, '');
      const currentActive = downloads.filter((d) => d.status === 'downloading').length;
      const shouldQueue =
        appSettings.downloadLimitsEnabled && currentActive >= appSettings.maxConcurrentDownloads;

      const task: DownloadTask = {
        id: `dl-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
        video,
        quality,
        format: isAudio ? 'M4A' : 'MP4',
        status: shouldQueue ? 'queued' : 'downloading',
        progress: shouldQueue ? 0 : 4,
        totalMb,
        downloadedMb: shouldQueue ? 0 : totalMb * 0.04,
        speedMbps: shouldQueue ? 0 : 22.4,
        savedPath: `${baseDir}\\${safeFile}.${isAudio ? 'm4a' : 'mp4'}`,
        createdAt: new Date().toISOString().slice(0, 10),
      };
      setDownloads((prev) => [task, ...prev]);
      showToast(
        shouldQueue
          ? `Queued "${video.title}" (${quality})`
          : `Downloading "${video.title}" (${quality})`
      );
    },
    [
      downloads,
      registerVideos,
      showToast,
      appSettings.downloadDir,
      appSettings.smartNamingEnabled,
      appSettings.defaultDownloadQuality,
      appSettings.filenameTemplate,
      appSettings.downloadLimitsEnabled,
      appSettings.maxConcurrentDownloads,
    ]
  );

  const openVideoFromInputText = useCallback(
    async (text: string) => {
      const cleaned = text.trim();
      if (!cleaned) return;
      const videoId = extractYoutubeVideoId(cleaned);
      if (videoId) {
        setPasteModalOpen(false);
        setPasteModalText('');
        showToast(`Opening video ${videoId}...`);
        try {
          const res = await fetch(`/api/innertube/player?videoId=${encodeURIComponent(videoId)}`);
          const data = await res.json();
          const details = data?.videoDetails;
          const item: VideoItem = {
            id: videoId,
            title: details?.title || `YouTube Video (${videoId})`,
            channel: details?.author || 'YouTube',
            duration: '',
            durationSeconds: Number(details?.lengthSeconds) || 0,
            views: details?.viewCount ? `${Number(details.viewCount).toLocaleString()} views` : '',
            publishedText: '',
            thumbnailUrl: `https://i.ytimg.com/vi/${videoId}/hqdefault.jpg`,
            description: details?.shortDescription || '',
          };
          handlePlayVideo(item);
        } catch {
          handlePlayVideo({
            id: videoId,
            title: `YouTube Video (${videoId})`,
            channel: 'YouTube',
            duration: '',
            durationSeconds: 0,
            views: '',
            publishedText: '',
            thumbnailUrl: `https://i.ytimg.com/vi/${videoId}/hqdefault.jpg`,
            description: '',
          });
        }
      } else {
        setPasteModalOpen(false);
        setPasteModalText('');
        setSearchQuery(cleaned);
        setActiveView('search');
      }
    },
    [handlePlayVideo, showToast]
  );

  const handlePasteLink = useCallback(async () => {
    try {
      const text = await navigator.clipboard.readText();
      if (text && text.trim()) {
        await openVideoFromInputText(text);
        return;
      }
    } catch {
      // Browser clipboard read blocked in iframe — show clean paste modal
    }
    setPasteModalText('');
    setPasteModalOpen(true);
  }, [openVideoFromInputText]);

  // Global Keyboard Shortcuts
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      const target = e.target as HTMLElement | null;
      const isTyping =
        target &&
        (target.tagName === 'INPUT' ||
          target.tagName === 'TEXTAREA' ||
          target.isContentEditable);

      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') {
        if (appSettings.commandPaletteEnabled) {
          e.preventDefault();
          setCommandPaletteOpen((open) => !open);
        }
        return;
      }

      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'v' && !isTyping) {
        e.preventDefault();
        void handlePasteLink();
        return;
      }
      if (isTyping) return;

      if (e.key === '?') {
        e.preventDefault();
        setShowShortcuts((s) => !s);
        return;
      }
      if (e.key === '/') {
        e.preventDefault();
        setPlayerMode((m) => (m === 'cinema' && activeVideo ? 'pip' : m));
        setActiveView('search');
        return;
      }
      if (e.key === 'Escape') {
        if (commandPaletteOpen) setCommandPaletteOpen(false);
        else if (contextMenu) setContextMenu(null);
        else if (pasteModalOpen) setPasteModalOpen(false);
        else if (showShortcuts) setShowShortcuts(false);
        else if (playlistModalVideo) setPlaylistModalVideo(null);
        else if (playerMode === 'cinema') {
          setPlayerMode('hidden');
          setIsPlaying(false);
        } else if (activeChannelName) {
          setActiveChannelName(null);
        }
        return;
      }
      if (!activeVideo || playerMode === 'hidden') {
        if (e.key >= '1' && e.key <= '5') {
          const map: Record<string, AppView> = {
            '1': 'home',
            '2': 'search',
            '3': 'playlists',
            '4': 'downloads',
            '5': 'settings',
          };
          setActiveChannelName(null);
          setActiveView(map[e.key]);
        }
        return;
      }

      // Let VideoPlayerView own Space (tap play/pause vs hold 2x boost) and J/L (iframe seek) in Cinema mode
      if (e.key.toLowerCase() === 'k' && !e.repeat) {
        e.preventDefault();
        setIsPlaying((p) => !p);
      } else if (e.key === ' ' && playerMode !== 'cinema' && !e.repeat) {
        e.preventDefault();
        setIsPlaying((p) => !p);
      } else if (e.key.toLowerCase() === 'j' && playerMode !== 'cinema') {
        setCurrentTime((t) => Math.max(0, t - 10));
      } else if (e.key.toLowerCase() === 'l' && playerMode !== 'cinema') {
        setCurrentTime((t) => Math.min(activeVideo.durationSeconds || 600, t + 10));
      } else if (e.key.toLowerCase() === 'm' && !e.repeat) {
        setIsMuted((m) => !m);
      } else if (e.key.toLowerCase() === 'p' && !e.repeat) {
        setPlayerMode((m) => (m === 'cinema' ? 'pip' : 'cinema'));
      } else if (e.key >= '1' && e.key <= '5' && !appSettings.arrowVolumeEnabled) {
        const map: Record<string, AppView> = {
          '1': 'home',
          '2': 'search',
          '3': 'playlists',
          '4': 'downloads',
          '5': 'settings',
        };
        if (playerMode === 'cinema' && activeVideo) setPlayerMode('pip');
        setActiveChannelName(null);
        setActiveView(map[e.key]);
      }
    };

    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [
    activeVideo,
    playerMode,
    showShortcuts,
    playlistModalVideo,
    pasteModalOpen,
    commandPaletteOpen,
    contextMenu,
    activeChannelName,
    handlePasteLink,
    appSettings.commandPaletteEnabled,
    appSettings.arrowVolumeEnabled,
  ]);

  const selectView = (view: AppView) => {
    if (playerMode === 'cinema' && activeVideo) setPlayerMode('pip');
    if (view === 'home') setOfflineMode(false);
    setActiveChannelName(null);
    setActiveView(view);
    setDockFolded(false);
    window.scrollTo({ top: 0, behavior: 'smooth' });
  };

  const handleOpenChannel = useCallback(
    (channelName: string) => {
      const cleaned = channelName.trim();
      if (!cleaned) return;
      if (playerMode === 'cinema' && activeVideo) {
        setPlayerMode('pip');
      }
      setOfflineMode(false);
      setActiveChannelName(cleaned);
      setDockFolded(false);
      window.scrollTo({ top: 0, behavior: 'smooth' });
    },
    [playerMode, activeVideo]
  );

  const handleClearAllHistory = useCallback(() => {
    setWatchHistory([]);
    setSearchHistory([]);
    setSettingsStatus('Cleared watch history, search chips, and resume timestamps.');
    showToast('Watch & search history cleared');
    if (topic === 'history') {
      setHomeVideos([]);
    }
  }, [topic, showToast]);

  const handleResetAlgorithmCache = useCallback(() => {
    setWatchHistory([]);
    setTopic('for-you');
    setSettingsStatus('Algorithm cache reset to default suggestions.');
    showToast('Algorithm cache reset — suggestions restored to default');
    if (!offlineMode) {
      void fetchHomeFeed('for-you', [], subscriptions);
    }
  }, [fetchHomeFeed, offlineMode, showToast, subscriptions]);

  const handleClearMediaCache = useCallback(() => {
    setKnownVideos([]);
    setSettingsStatus('Media & metadata cache cleared.');
    showToast('Media cache cleared & feed refreshed');
    if (!offlineMode) {
      void fetchHomeFeed(topic, watchHistory, subscriptions);
    }
  }, [fetchHomeFeed, offlineMode, showToast, topic, watchHistory, subscriptions]);

  const handleResetAllSettings = useCallback(() => {
    setThemeConfig(DEFAULT_THEME_CONFIG);
    setAppSettings(DEFAULT_APP_SETTINGS);
    setSleepTimer({ mode: 'off' });
    setSettingsStatus('All settings restored to defaults.');
    showToast('All settings restored to defaults');
  }, [showToast]);

  const handleExportBackup = useCallback(() => {
    const payload = {
      exportedAt: new Date().toISOString(),
      themeConfig,
      appSettings,
      playlists,
      subscriptions,
      watchHistory,
      searchHistory,
    };
    const blob = new Blob([JSON.stringify(payload, null, 2)], { type: 'application/json' });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = 'WinTube_Backup.json';
    a.click();
    URL.revokeObjectURL(url);
    setSettingsStatus('Exported WinTube_Backup.json');
    showToast('Library backup exported (WinTube_Backup.json)');
  }, [themeConfig, appSettings, playlists, subscriptions, watchHistory, searchHistory, showToast]);

  const handleImportBackup = useCallback(
    (rawJson: string) => {
      try {
        const parsed = JSON.parse(rawJson) as Record<string, unknown>;
        if (parsed.themeConfig && typeof parsed.themeConfig === 'object') {
          setThemeConfig({ ...DEFAULT_THEME_CONFIG, ...(parsed.themeConfig as Partial<ThemeConfig>) });
        }
        if (parsed.appSettings && typeof parsed.appSettings === 'object') {
          setAppSettings({ ...DEFAULT_APP_SETTINGS, ...(parsed.appSettings as Partial<AppSettings>) });
        }
        if (Array.isArray(parsed.playlists)) setPlaylists(parsed.playlists as Playlist[]);
        if (Array.isArray(parsed.subscriptions))
          setSubscriptions(parsed.subscriptions as ChannelSubscription[]);
        if (Array.isArray(parsed.watchHistory))
          setWatchHistory(parsed.watchHistory as WatchHistoryEntry[]);
        if (Array.isArray(parsed.searchHistory))
          setSearchHistory(parsed.searchHistory as string[]);
        setSettingsStatus('Restored library backup successfully.');
        showToast('Library backup restored');
      } catch {
        setSettingsStatus('Invalid backup JSON file.');
        showToast('Could not parse backup JSON');
      }
    },
    [showToast]
  );

  const handleImportSubscriptions = useCallback(
    (rawText: string, fileName: string) => {
      try {
        const parsed = parseSubscriptionsImport(rawText, fileName);
        if (parsed.length === 0) {
          setSettingsStatus('No channels found in that file.');
          showToast('No subscriptions found in file');
          return;
        }
        let added = 0;
        setSubscriptions((prev) => {
          const seenKeys = new Set(prev.map((s) => s.key.toLowerCase()));
          const seenNames = new Set(prev.map((s) => s.name.toLowerCase()));
          const fresh: ChannelSubscription[] = [];
          for (const sub of parsed) {
            const k = sub.key.toLowerCase();
            const n = sub.name.toLowerCase();
            if (!seenKeys.has(k) && !seenNames.has(n)) {
              seenKeys.add(k);
              seenNames.add(n);
              fresh.push(sub);
            }
          }
          added = fresh.length;
          return [...fresh, ...prev];
        });
        setSettingsStatus(`Imported ${parsed.length} channels (${added} new).`);
        showToast(`Imported ${added} new subscriptions`);
      } catch {
        setSettingsStatus('Could not parse subscriptions CSV/JSON file.');
        showToast('Invalid subscriptions file');
      }
    },
    [showToast]
  );

  const handleCheckUpdates = useCallback(async () => {
    const repo = appSettings.updateRepo.trim().replace(/^https?:\/\/github\.com\//i, '').replace(/\/+$/, '');
    if (!/^[a-zA-Z0-9_.-]+\/[a-zA-Z0-9_.-]+$/.test(repo)) {
      setUpdateState({
        status: 'error',
        currentVersion: CURRENT_APP_VERSION,
        message: 'Enter your GitHub repo (owner/repo) above to check releases.',
      });
      return;
    }
    setUpdateState({
      status: 'checking',
      currentVersion: CURRENT_APP_VERSION,
      message: `Checking ${repo}…`,
    });
    try {
      const res = await fetch(`https://api.github.com/repos/${repo}/releases/latest`, {
        headers: { Accept: 'application/vnd.github+json' },
      });
      if (!res.ok) {
        setUpdateState({
          status: 'error',
          currentVersion: CURRENT_APP_VERSION,
          message: res.status === 404 ? `No releases found for ${repo}.` : `GitHub returned ${res.status}.`,
        });
        return;
      }
      const data = (await res.json()) as { tag_name?: string; html_url?: string };
      const latestTag = (data.tag_name || '').replace(/^v/i, '').trim();
      if (!latestTag) {
        setUpdateState({
          status: 'error',
          currentVersion: CURRENT_APP_VERSION,
          message: 'Latest release did not contain a version tag.',
        });
        return;
      }
      const newer = compareSemver(latestTag, CURRENT_APP_VERSION) > 0;
      setUpdateState({
        status: newer ? 'available' : 'up-to-date',
        currentVersion: CURRENT_APP_VERSION,
        latestVersion: latestTag,
        releaseUrl: data.html_url,
        message: newer
          ? `Version v${latestTag} is available (current v${CURRENT_APP_VERSION}).`
          : `You are up to date on v${CURRENT_APP_VERSION}.`,
      });
    } catch {
      setUpdateState({
        status: 'error',
        currentVersion: CURRENT_APP_VERSION,
        message: 'Could not reach GitHub API. Check your connection.',
      });
    }
  }, [appSettings.updateRepo]);

  const handleCardContextMenu = useCallback(
    (e: React.MouseEvent, video: VideoItem) => {
      if (!appSettings.contextMenuEnabled) return;
      e.preventDefault();
      e.stopPropagation();
      registerVideos([video]);
      setContextMenu({ video, x: e.clientX, y: e.clientY });
    },
    [appSettings.contextMenuEnabled, registerVideos]
  );

  const handleQuickActionVideo = useCallback(
    async (videoId: string, action: 'play' | 'queue' | 'download') => {
      setClipboardPrompt(null);
      try {
        const res = await fetch(`/api/innertube/player?videoId=${encodeURIComponent(videoId)}`);
        const data = await res.json();
        const details = data?.videoDetails;
        const item: VideoItem = {
          id: videoId,
          title: details?.title || `YouTube Video (${videoId})`,
          channel: details?.author || 'YouTube',
          duration: '',
          durationSeconds: Number(details?.lengthSeconds) || 0,
          views: details?.viewCount ? `${Number(details.viewCount).toLocaleString()} views` : '',
          publishedText: '',
          thumbnailUrl: `https://i.ytimg.com/vi/${videoId}/hqdefault.jpg`,
          description: details?.shortDescription || '',
        };
        if (action === 'play') handlePlayVideo(item);
        else if (action === 'queue') handleAddToQueue(item);
        else handleEnqueueDownload(item);
      } catch {
        const fallback: VideoItem = {
          id: videoId,
          title: `YouTube Video (${videoId})`,
          channel: 'YouTube',
          duration: '',
          durationSeconds: 0,
          views: '',
          publishedText: '',
          thumbnailUrl: `https://i.ytimg.com/vi/${videoId}/hqdefault.jpg`,
          description: '',
        };
        if (action === 'play') handlePlayVideo(fallback);
        else if (action === 'queue') handleAddToQueue(fallback);
        else handleEnqueueDownload(fallback);
      }
    },
    [handlePlayVideo, handleAddToQueue, handleEnqueueDownload]
  );

  return (
    <div
      className="relative min-h-screen text-slate-100 transition-colors duration-300"
      style={{ backgroundColor: 'var(--at-bg)' }}
    >
      <div aria-hidden="true" className="pointer-events-none fixed inset-0 -z-10 overflow-hidden">
        <div
          className="absolute -top-40 left-1/4 h-[520px] w-[520px] rounded-full opacity-15 blur-[130px] transition-colors duration-500"
          style={{ backgroundColor: 'var(--at-accent)' }}
        />
      </div>

      {/* Full-Bleed Dynamic Workspace */}
      <main className="mx-auto max-w-[1680px] px-6 pt-5 pb-24">
        <AnimatePresence mode="wait">
          {playerMode === 'cinema' && activeVideo ? (
            <motion.div
              key={`player-${activeVideo.id}`}
              initial={{ opacity: 0, y: 8 }}
              animate={{ opacity: 1, y: 0 }}
              exit={{ opacity: 0, y: -6 }}
              transition={{ duration: 0.16 }}
            >
              <VideoPlayerView
                video={activeVideo}
                isPlaying={isPlaying}
                isMuted={isMuted}
                playbackRate={playbackRate}
                currentTime={currentTime}
                offlineMode={offlineMode}
                settings={appSettings}
                sleepTimerLabel={sleepTimerLabel}
                sleepEndOfVideo={sleepTimer.mode === 'end-of-video'}
                explicitQueue={explicitQueue}
                relatedVideos={relatedQueue}
                isSubscribed={isSubscribed}
                onToggleSubscribe={handleToggleSubscribe}
                onTogglePlay={() => setIsPlaying((p) => !p)}
                onToggleMute={() => setIsMuted((m) => !m)}
                onSetVolume={(vol01) =>
                  setAppSettings((s) => ({ ...s, volume: Math.min(1, Math.max(0, vol01)) }))
                }
                onChangeSpeed={setPlaybackRate}
                onSeekRelative={(delta) =>
                  setCurrentTime((t) =>
                    Math.min(activeVideo.durationSeconds || 600, Math.max(0, t + delta))
                  )
                }
                onSeekAbsolute={(sec) => setCurrentTime(sec)}
                onReportTime={handleReportTime}
                onCycleSleepTimer={cycleSleepTimer}
                onCycleEqPreset={() =>
                  setAppSettings((s) => ({ ...s, eqPreset: (s.eqPreset + 1) % 5 }))
                }
                onToggleCaptionsSetting={(enabled) =>
                  setAppSettings((s) => ({ ...s, captionsEnabled: enabled }))
                }
                onAddToQueue={handleAddToQueue}
                onRemoveFromQueue={(idx) =>
                  setExplicitQueue((prev) => prev.filter((_, i) => i !== idx))
                }
                onClearQueue={() => setExplicitQueue([])}
                onPlayNextInQueue={handlePlayNextInQueue}
                onSleepTimerPause={() => {
                  setSleepTimer({ mode: 'off' });
                  setIsPlaying(false);
                }}
                onDetachPip={() => setPlayerMode('pip')}
                onClose={() => {
                  setPlayerMode('hidden');
                  setIsPlaying(false);
                }}
                onDownload={handleEnqueueDownload}
                onAddToPlaylist={(v) => {
                  registerVideos([v]);
                  setPlaylistModalVideo(v);
                }}
                onPlayRelated={(v) => handlePlayVideo(v)}
                onOpenChannel={handleOpenChannel}
                notes={activeVideoNotes}
                onAddNote={handleAddNote}
                onDeleteNote={handleDeleteNote}
              />
            </motion.div>
          ) : activeChannelName ? (
            <motion.div
              key={`channel-${activeChannelName}`}
              initial={{ opacity: 0, y: 6 }}
              animate={{ opacity: 1, y: 0 }}
              exit={{ opacity: 0, y: -4 }}
              transition={{ duration: 0.15 }}
            >
              <ChannelView
                channelQuery={activeChannelName}
                watchLaterEnabled={appSettings.watchLaterEnabled}
                watchLaterIds={watchLaterIds}
                filterVideo={(v) => filterVideo(v)}
                onToggleWatchLater={handleToggleWatchLater}
                onCardContextMenu={handleCardContextMenu}
                isSubscribed={isSubscribed}
                onToggleSubscribe={handleToggleSubscribe}
                onBack={() => setActiveChannelName(null)}
                onPlayVideo={(v, q) => handlePlayVideo(v, q)}
                onDownloadVideo={handleEnqueueDownload}
                onAddToPlaylist={(v) => {
                  registerVideos([v]);
                  setPlaylistModalVideo(v);
                }}
                onAddToQueue={handleAddToQueue}
              />
            </motion.div>
          ) : (
            <motion.div
              key={activeView}
              initial={{ opacity: 0, y: 6 }}
              animate={{ opacity: 1, y: 0 }}
              exit={{ opacity: 0, y: -4 }}
              transition={{ duration: 0.15 }}
            >
              {activeView === 'home' && (
                <DiscoverView
                  videos={visibleHomeVideos}
                  loading={loadingHome}
                  error={homeError}
                  topic={topic}
                  offlineVideos={offlineVideos}
                  offlineMode={offlineMode}
                  watchLaterEnabled={appSettings.watchLaterEnabled}
                  watchLaterIds={watchLaterIds}
                  hideWatchedEnabled={appSettings.hideWatchedEnabled}
                  hiddenCount={hiddenHomeCount}
                  onToggleWatchLater={handleToggleWatchLater}
                  onToggleHideWatched={() =>
                    setAppSettings((s) => ({ ...s, hideWatchedEnabled: !s.hideWatchedEnabled }))
                  }
                  onCardContextMenu={handleCardContextMenu}
                  onSelectTopic={setTopic}
                  onRefresh={() => void fetchHomeFeed(topic, watchHistory, subscriptions)}
                  onPlayVideo={(v) => handlePlayVideo(v, offlineMode ? offlineVideos : visibleHomeVideos)}
                  onDownloadVideo={handleEnqueueDownload}
                  onAddToPlaylist={(v) => {
                    registerVideos([v]);
                    setPlaylistModalVideo(v);
                  }}
                  onAddToQueue={handleAddToQueue}
                  onPasteLink={() => void handlePasteLink()}
                  onQuickSearch={(q) => {
                    setSearchQuery(q);
                    setActiveView('search');
                  }}
                  onOpenChannel={handleOpenChannel}
                />
              )}

              {activeView === 'search' && (
                <SearchView
                  initialQuery={searchQuery}
                  offlineMode={offlineMode}
                  offlineVideos={offlineVideos}
                  searchHistory={searchHistory}
                  watchLaterEnabled={appSettings.watchLaterEnabled}
                  watchLaterIds={watchLaterIds}
                  filterVideo={(v) => filterVideo(v)}
                  onToggleWatchLater={handleToggleWatchLater}
                  onCardContextMenu={handleCardContextMenu}
                  onRecordSearch={(q) => {
                    if (!appSettings.historyEnabled) return;
                    setSearchHistory((prev) =>
                      [q, ...prev.filter((item) => item.toLowerCase() !== q.toLowerCase())].slice(
                        0,
                        12
                      )
                    );
                  }}
                  onRemoveSearchHistory={(q) =>
                    setSearchHistory((prev) => prev.filter((item) => item !== q))
                  }
                  onPasteLink={() => void handlePasteLink()}
                  onPlayVideo={(v) => handlePlayVideo(v)}
                  onDownloadVideo={handleEnqueueDownload}
                  onAddToPlaylist={(v) => {
                    registerVideos([v]);
                    setPlaylistModalVideo(v);
                  }}
                  onAddToQueue={handleAddToQueue}
                  onOpenChannel={handleOpenChannel}
                />
              )}

              {activeView === 'playlists' && (
                <PlaylistsView
                  playlists={playlists}
                  videoLookup={videoLookup}
                  playlistToolsEnabled={appSettings.playlistToolsEnabled}
                  onCreatePlaylist={(name, description) => {
                    const pl: Playlist = {
                      id: `pl-${Date.now()}`,
                      name,
                      description,
                      createdAt: new Date().toISOString().slice(0, 10),
                      videoIds: [],
                    };
                    setPlaylists((prev) => [pl, ...prev]);
                    showToast(`Created "${name}"`);
                  }}
                  onRenamePlaylist={(id, name) => {
                    setPlaylists((prev) =>
                      prev.map((p) => (p.id === id ? { ...p, name } : p))
                    );
                  }}
                  onDeletePlaylist={(id) => {
                    setPlaylists((prev) => prev.filter((p) => p.id !== id));
                  }}
                  onRemoveVideo={(playlistId, videoId) => {
                    setPlaylists((prev) =>
                      prev.map((p) =>
                        p.id === playlistId
                          ? { ...p, videoIds: p.videoIds.filter((id) => id !== videoId) }
                          : p
                      )
                    );
                  }}
                  onReorderVideo={(playlistId, videoId, direction) => {
                    setPlaylists((prev) =>
                      prev.map((p) => {
                        if (p.id !== playlistId) return p;
                        const idx = p.videoIds.indexOf(videoId);
                        if (idx === -1) return p;
                        const target = direction === 'up' ? idx - 1 : idx + 1;
                        if (target < 0 || target >= p.videoIds.length) return p;
                        const nextIds = [...p.videoIds];
                        [nextIds[idx], nextIds[target]] = [nextIds[target], nextIds[idx]];
                        return { ...p, videoIds: nextIds };
                      })
                    );
                  }}
                  onPlayPlaylist={(videos) => {
                    if (videos[0]) handlePlayVideo(videos[0], videos);
                  }}
                  onBatchDownloadPlaylist={(videos, audioOnly) => {
                    const quality = audioOnly
                      ? 'Audio M4A'
                      : appSettings.smartNamingEnabled
                        ? appSettings.defaultDownloadQuality
                        : '1080p';
                    videos.forEach((v) => handleEnqueueDownload(v, quality));
                    showToast(
                      `Queued ${videos.length} ${audioOnly ? 'audio' : 'video'} downloads`
                    );
                  }}
                  onPlayVideo={(v) => handlePlayVideo(v)}
                />
              )}

              {activeView === 'downloads' && (
                <DownloadsView
                  downloads={downloads}
                  downloadDir={appSettings.downloadDir}
                  smartNamingEnabled={appSettings.smartNamingEnabled}
                  defaultQuality={appSettings.defaultDownloadQuality}
                  filenameTemplate={appSettings.filenameTemplate}
                  downloadLimitsEnabled={appSettings.downloadLimitsEnabled}
                  maxConcurrent={appSettings.maxConcurrentDownloads}
                  bandwidthCapMbps={appSettings.bandwidthCapMbps}
                  onTogglePause={(id) => {
                    setDownloads((prev) =>
                      prev.map((d) =>
                        d.id === id
                          ? {
                              ...d,
                              status:
                                d.status === 'paused'
                                  ? appSettings.downloadLimitsEnabled &&
                                    prev.filter((x) => x.status === 'downloading').length >=
                                      appSettings.maxConcurrentDownloads
                                    ? 'queued'
                                    : 'downloading'
                                  : 'paused',
                              speedMbps: 0,
                            }
                          : d
                      )
                    );
                  }}
                  onRetry={(id) => {
                    setDownloads((prev) =>
                      prev.map((d) =>
                        d.id === id ? { ...d, status: 'queued', speedMbps: 0 } : d
                      )
                    );
                  }}
                  onRemove={(id) => {
                    setDownloads((prev) => prev.filter((d) => d.id !== id));
                  }}
                  onPlayOffline={(v) => {
                    setOfflineMode(false);
                    handlePlayVideo(v, offlineVideos);
                  }}
                />
              )}

              {activeView === 'settings' && (
                <SettingsView
                  config={themeConfig}
                  onChangeTheme={setThemeConfig}
                  settings={appSettings}
                  onUpdateSettings={(patch) => {
                    setAppSettings((prev) => ({ ...prev, ...patch }));
                    if (patch.downloadDir) {
                      setSettingsStatus(`Download folder set to ${patch.downloadDir}`);
                    }
                  }}
                  sleepTimerLabel={sleepTimerLabel}
                  onSetSleepTimer={setSleepTimerMinutes}
                  watchedCount={watchHistory.length}
                  subscriptionsCount={subscriptions.length}
                  onClearAllHistory={handleClearAllHistory}
                  onResetAlgorithmCache={handleResetAlgorithmCache}
                  onClearMediaCache={handleClearMediaCache}
                  onExportBackup={handleExportBackup}
                  onImportBackup={handleImportBackup}
                  onImportSubscriptions={handleImportSubscriptions}
                  updateState={updateState}
                  onCheckUpdates={() => void handleCheckUpdates()}
                  onResetAllSettings={handleResetAllSettings}
                  onOpenShortcuts={() => setShowShortcuts(true)}
                  statusMessage={settingsStatus}
                />
              )}
            </motion.div>
          )}
        </AnimatePresence>
      </main>

      <FloatingDock
        activeView={activeView}
        onSelectView={selectView}
        activeDownloadCount={activeDownloadCount}
        dockWidth={appSettings.dockWidth}
        dockHeight={appSettings.dockHeight}
        folded={dockFolded}
        onUnfold={() => setDockFolded(false)}
      />

      <AnimatePresence>
        {playerMode === 'pip' && activeVideo && (
          <FloatingPipWindow
            video={activeVideo}
            isPlaying={isPlaying}
            isMuted={isMuted}
            playbackRate={playbackRate}
            volume={appSettings.volume}
            currentTime={currentTime}
            offlineMode={offlineMode}
            onTogglePlay={() => setIsPlaying((p) => !p)}
            onPrevTrack={handlePlayPrevTrack}
            onNextTrack={handlePlayNextInQueue}
            onExpand={() => setPlayerMode('cinema')}
            onClose={() => {
              setPlayerMode('hidden');
              setIsPlaying(false);
            }}
          />
        )}
      </AnimatePresence>

      {/* Clipboard Fallback Modal for Paste YouTube Link */}
      {pasteModalOpen && (
        <div
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/65 backdrop-blur-sm p-4"
          onClick={() => setPasteModalOpen(false)}
        >
          <form
            onClick={(e) => e.stopPropagation()}
            onSubmit={(e) => {
              e.preventDefault();
              void openVideoFromInputText(pasteModalText);
            }}
            className="glass-dock w-full max-w-md rounded-2xl p-5 space-y-4"
          >
            <div className="flex items-center justify-between gap-3">
              <div className="flex items-center gap-2 text-sm font-bold text-white">
                <Clipboard className="h-4 w-4" style={{ color: 'var(--at-accent-text)' }} />
                <span>Open YouTube Link or Search</span>
              </div>
              <button
                type="button"
                onClick={() => setPasteModalOpen(false)}
                className="rounded-lg p-1 text-slate-400 hover:bg-white/10 hover:text-white cursor-pointer"
              >
                <X className="h-4 w-4" />
              </button>
            </div>
            <input
              type="text"
              autoFocus
              value={pasteModalText}
              onChange={(e) => setPasteModalText(e.target.value)}
              placeholder="Paste youtube.com/watch?v=..., youtu.be/..., or keywords"
              className="glass-panel w-full rounded-xl px-3.5 py-2.5 text-xs text-white placeholder:text-slate-400 focus:border-white/30 focus:outline-none"
            />
            <div className="flex justify-end gap-2">
              <button
                type="button"
                onClick={() => setPasteModalOpen(false)}
                className="rounded-xl bg-white/10 px-4 py-2 text-xs font-semibold text-slate-200 hover:bg-white/15 cursor-pointer"
              >
                Cancel
              </button>
              <button
                type="submit"
                className="rounded-xl px-4 py-2 text-xs font-bold text-white cursor-pointer"
                style={{ backgroundColor: 'var(--at-accent)' }}
              >
                Open in WinTube
              </button>
            </div>
          </form>
        </div>
      )}

      {playlistModalVideo && (
        <PlaylistPickerModal
          video={playlistModalVideo}
          playlists={playlists}
          onToggleInPlaylist={(playlistId, videoId) => {
            setPlaylists((prev) =>
              prev.map((p) => {
                if (p.id !== playlistId) return p;
                const exists = p.videoIds.includes(videoId);
                return {
                  ...p,
                  videoIds: exists
                    ? p.videoIds.filter((id) => id !== videoId)
                    : [...p.videoIds, videoId],
                };
              })
            );
          }}
          onCreateAndAdd={(name, videoId) => {
            const created: Playlist = {
              id: `pl-${Date.now()}`,
              name,
              description: '',
              createdAt: new Date().toISOString().slice(0, 10),
              videoIds: [videoId],
            };
            setPlaylists((prev) => [created, ...prev]);
            showToast(`Saved to "${name}"`);
          }}
          onClose={() => setPlaylistModalVideo(null)}
        />
      )}

      {showShortcuts && <ShortcutsModal onClose={() => setShowShortcuts(false)} />}

      {contextMenu && (
        <VideoContextMenu
          video={contextMenu.video}
          x={contextMenu.x}
          y={contextMenu.y}
          watchLaterEnabled={appSettings.watchLaterEnabled}
          isInWatchLater={watchLaterIds.has(contextMenu.video.id)}
          channelFilterEnabled={appSettings.channelFilterEnabled}
          defaultQuality={appSettings.smartNamingEnabled ? appSettings.defaultDownloadQuality : '1080p'}
          onClose={() => setContextMenu(null)}
          onPlay={(v) => handlePlayVideo(v)}
          onPlayInPip={handlePlayInPip}
          onAddToQueue={handleAddToQueue}
          onToggleWatchLater={handleToggleWatchLater}
          onAddToPlaylist={(v) => {
            registerVideos([v]);
            setPlaylistModalVideo(v);
          }}
          onOpenChannel={handleOpenChannel}
          onMuteChannel={handleMuteChannel}
          onCopyLink={handleCopyLink}
          onDownload={handleEnqueueDownload}
        />
      )}

      {commandPaletteOpen && (
        <CommandPalette
          activeView={activeView}
          hideWatchedEnabled={appSettings.hideWatchedEnabled}
          currentThemeId={themeConfig.presetId}
          eqPreset={appSettings.eqPreset}
          sleepTimerLabel={sleepTimerLabel}
          onClose={() => setCommandPaletteOpen(false)}
          onSelectView={selectView}
          onSearchQuery={(q) => {
            setSearchQuery(q);
            setActiveView('search');
          }}
          onPasteUrl={() => void handlePasteLink()}
          onToggleHideWatched={() =>
            setAppSettings((s) => ({ ...s, hideWatchedEnabled: !s.hideWatchedEnabled }))
          }
          onSelectTheme={(id: ThemePresetId) =>
            setThemeConfig((prev) => ({ ...prev, presetId: id }))
          }
          onSelectEq={(idx) => setAppSettings((s) => ({ ...s, eqPreset: idx }))}
          onCycleSleepTimer={cycleSleepTimer}
          onOpenShortcuts={() => setShowShortcuts(true)}
        />
      )}

      <AnimatePresence>
        {clipboardPrompt && (
          <motion.div
            initial={{ opacity: 0, y: 14 }}
            animate={{ opacity: 1, y: 0 }}
            exit={{ opacity: 0, y: 14 }}
            className="glass-dock fixed right-5 bottom-22 z-50 flex flex-wrap items-center gap-2.5 rounded-2xl px-3.5 py-2.5 text-xs text-white shadow-2xl"
          >
            <Clipboard className="h-3.5 w-3.5 shrink-0" style={{ color: 'var(--at-accent-text)' }} />
            <span className="max-w-[190px] truncate font-medium">
              Link detected: <span className="font-mono text-slate-300">{clipboardPrompt.videoId}</span>
            </span>
            <div className="flex items-center gap-1.5">
              <button
                type="button"
                onClick={() => void handleQuickActionVideo(clipboardPrompt.videoId, 'play')}
                className="flex items-center gap-1 rounded-lg px-2.5 py-1 text-[11px] font-bold text-white cursor-pointer"
                style={{ backgroundColor: 'var(--at-accent)' }}
              >
                <Play className="h-3 w-3" /> Play
              </button>
              <button
                type="button"
                onClick={() => void handleQuickActionVideo(clipboardPrompt.videoId, 'queue')}
                className="flex items-center gap-1 rounded-lg bg-white/10 px-2.5 py-1 text-[11px] font-semibold text-slate-100 hover:bg-white/15 cursor-pointer"
              >
                <ListPlus className="h-3 w-3" /> Queue
              </button>
              <button
                type="button"
                onClick={() => void handleQuickActionVideo(clipboardPrompt.videoId, 'download')}
                className="flex items-center gap-1 rounded-lg bg-white/10 px-2.5 py-1 text-[11px] font-semibold text-slate-100 hover:bg-white/15 cursor-pointer"
              >
                <Download className="h-3 w-3" /> Save
              </button>
              <button
                type="button"
                onClick={() => setClipboardPrompt(null)}
                className="rounded-lg p-1 text-slate-400 hover:bg-white/10 hover:text-white cursor-pointer"
                aria-label="Dismiss clipboard prompt"
              >
                <X className="h-3.5 w-3.5" />
              </button>
            </div>
          </motion.div>
        )}
      </AnimatePresence>

      <AnimatePresence>
        {toast && (
          <motion.div
            initial={{ opacity: 0, y: 12 }}
            animate={{ opacity: 1, y: 0 }}
            exit={{ opacity: 0, y: 12 }}
            className="glass-dock fixed bottom-22 left-1/2 z-50 -translate-x-1/2 rounded-2xl px-4 py-2 text-xs font-medium text-white shadow-xl"
          >
            {toast}
          </motion.div>
        )}
      </AnimatePresence>
    </div>
  );
}
