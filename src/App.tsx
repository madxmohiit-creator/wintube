import { useCallback, useEffect, useMemo, useState } from 'react';
import { AnimatePresence, motion } from 'motion/react';
import { ChannelView } from './components/ChannelView';
import { DiscoverView } from './components/DiscoverView';
import { DownloadsView } from './components/DownloadsView';
import { FloatingDock } from './components/FloatingDock';
import { FloatingPipWindow } from './components/FloatingPipWindow';
import { PlaylistPickerModal } from './components/PlaylistPickerModal';
import { PlaylistsView } from './components/PlaylistsView';
import { SearchView } from './components/SearchView';
import { SettingsView } from './components/SettingsView';
import { ShortcutsModal } from './components/ShortcutsModal';
import { VideoPlayerView } from './components/VideoPlayerView';
import { applyThemeToDocument, DEFAULT_THEME_CONFIG } from './data/themes';
import type {
  AppView,
  DownloadTask,
  Playlist,
  ThemeConfig,
  VideoItem,
  WatchHistoryEntry,
} from './types';

const STORAGE_KEYS = {
  playlists: 'wintube_playlists_v1',
  downloads: 'wintube_downloads_v1',
  theme: 'wintube_theme_v1',
  history: 'wintube_watch_history_v1',
  ambient: 'wintube_ambient_v1',
};

function loadJson<T>(key: string, fallback: T): T {
  try {
    const raw = localStorage.getItem(key);
    if (!raw) return fallback;
    return JSON.parse(raw) as T;
  } catch {
    return fallback;
  }
}

export default function App() {
  const [activeView, setActiveView] = useState<AppView>('home');
  const [searchQuery, setSearchQuery] = useState('');
  const [offlineMode, setOfflineMode] = useState(false);

  // Live YouTube Home Feed + Official YouTube Watch-History Recommendations
  const [topic, setTopic] = useState('for-you');
  const [homeVideos, setHomeVideos] = useState<VideoItem[]>([]);
  const [isPersonalizedFeed, setIsPersonalizedFeed] = useState(false);
  const [loadingHome, setLoadingHome] = useState(true);
  const [homeError, setHomeError] = useState<string | null>(null);

  const [themeConfig, setThemeConfig] = useState<ThemeConfig>(() =>
    loadJson<ThemeConfig>(STORAGE_KEYS.theme, DEFAULT_THEME_CONFIG)
  );
  const [playlists, setPlaylists] = useState<Playlist[]>(() =>
    loadJson<Playlist[]>(STORAGE_KEYS.playlists, [])
  );
  const [downloads, setDownloads] = useState<DownloadTask[]>(() =>
    loadJson<DownloadTask[]>(STORAGE_KEYS.downloads, [])
  );
  const [watchHistory, setWatchHistory] = useState<WatchHistoryEntry[]>(() =>
    loadJson<WatchHistoryEntry[]>(STORAGE_KEYS.history, [])
  );
  const [knownVideos, setKnownVideos] = useState<VideoItem[]>([]);

  // Player & PiP State
  const [activeVideo, setActiveVideo] = useState<VideoItem | null>(null);
  const [playerMode, setPlayerMode] = useState<'hidden' | 'cinema' | 'pip'>('hidden');
  const [isPlaying, setIsPlaying] = useState(false);
  const [isMuted, setIsMuted] = useState(false);
  const [playbackRate, setPlaybackRate] = useState(1);
  const [currentTime, setCurrentTime] = useState(0);
  const [playQueue, setPlayQueue] = useState<VideoItem[]>([]);

  const [ambientMode, setAmbientMode] = useState<boolean>(() =>
    loadJson<boolean>(STORAGE_KEYS.ambient, true)
  );
  const [activeChannelName, setActiveChannelName] = useState<string | null>(null);
  const [settingsStatus, setSettingsStatus] = useState<string | null>(null);

  // Modals, Scroll-Folded Dock & Toast
  const [dockFolded, setDockFolded] = useState(false);
  const [playlistModalVideo, setPlaylistModalVideo] = useState<VideoItem | null>(null);
  const [showShortcuts, setShowShortcuts] = useState(false);
  const [toast, setToast] = useState<string | null>(null);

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

  const registerVideos = useCallback((items: VideoItem[]) => {
    if (items.length === 0) return;
    setKnownVideos((prev) => {
      const map = new Map(prev.map((v) => [v.id, v]));
      for (const item of items) map.set(item.id, item);
      return Array.from(map.values());
    });
  }, []);

  const fetchHomeFeed = useCallback(
    async (selectedTopic: string, historySnapshot: WatchHistoryEntry[]) => {
      setLoadingHome(true);
      setHomeError(null);
      try {
        // Use YouTube's official recommendation graph when watch history exists and viewing "For You"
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
              setIsPersonalizedFeed(true);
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
        setIsPersonalizedFeed(false);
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
      void fetchHomeFeed(topic, watchHistory);
    }
  }, [topic, offlineMode, watchHistory, fetchHomeFeed]);

  useEffect(() => {
    try {
      localStorage.setItem(STORAGE_KEYS.history, JSON.stringify(watchHistory));
    } catch {
      // ignore
    }
  }, [watchHistory]);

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
      localStorage.setItem(STORAGE_KEYS.ambient, JSON.stringify(ambientMode));
    } catch {
      // ignore
    }
  }, [ambientMode]);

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
    const hasActive = downloads.some((d) => d.status === 'downloading');
    if (!hasActive) return;

    const timer = setInterval(() => {
      setDownloads((prev) =>
        prev.map((item) => {
          if (item.status !== 'downloading') return item;
          const stepMb = 12 + Math.random() * 6;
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
        })
      );
    }, 500);
    return () => clearInterval(timer);
  }, [downloads]);

  useEffect(() => {
    if (!isPlaying || !activeVideo || playerMode === 'hidden') return;
    const timer = setInterval(() => {
      setCurrentTime((prev) => {
        const limit = Math.max(60, activeVideo.durationSeconds || 600);
        return prev + playbackRate >= limit ? 0 : prev + playbackRate;
      });
    }, 1000);
    return () => clearInterval(timer);
  }, [isPlaying, activeVideo, playerMode, playbackRate]);

  const videoLookup = useMemo(() => {
    const map = new Map<string, VideoItem>();
    for (const v of knownVideos) map.set(v.id, v);
    for (const v of homeVideos) map.set(v.id, v);
    for (const d of downloads) map.set(d.video.id, d.video);
    return map;
  }, [knownVideos, homeVideos, downloads]);

  const offlineVideos = useMemo(
    () => downloads.filter((d) => d.status === 'completed').map((d) => d.video),
    [downloads]
  );

  const activeDownloadCount = useMemo(
    () => downloads.filter((d) => d.status === 'downloading').length,
    [downloads]
  );

  const handlePlayVideo = useCallback(
    (video: VideoItem, customQueue?: VideoItem[]) => {
      registerVideos([video]);
      setActiveVideo(video);
      setCurrentTime(0);
      setIsPlaying(true);
      setPlayerMode('cinema');
      setPlayQueue(customQueue && customQueue.length > 0 ? customQueue : homeVideos);

      // Record watch for official YouTube recommendation algorithm
      setWatchHistory((prev) => {
        const existing = prev.find((h) => h.videoId === video.id);
        const updated: WatchHistoryEntry = {
          videoId: video.id,
          title: video.title,
          channel: video.channel,
          watchCount: existing ? existing.watchCount + 1 : 1,
          lastWatchedAt: Date.now(),
        };
        return [updated, ...prev.filter((h) => h.videoId !== video.id)].slice(0, 40);
      });

      // Also populate the player's Up Next queue with YouTube's official related videos for this video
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
              setPlayQueue(data.videos as VideoItem[]);
              registerVideos(data.videos as VideoItem[]);
            }
          })
          .catch(() => {});
      }
    },
    [registerVideos, homeVideos, offlineMode]
  );

  const handleEnqueueDownload = useCallback(
    (video: VideoItem, quality = '1080p') => {
      registerVideos([video]);
      const existing = downloads.find((d) => d.video.id === video.id);
      if (existing) {
        showToast(
          existing.status === 'completed'
            ? 'Already saved offline.'
            : 'Already downloading.'
        );
        return;
      }
      const lower = quality.toLowerCase();
      const isOpus = lower.includes('audio') || lower.includes('opus');
      const mins = Math.max(1.5, (video.durationSeconds || 300) / 60);
      const mbPerMin = lower.includes('2160') || lower.includes('4k')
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
      const safeFile = video.title.replace(/[^a-zA-Z0-9]+/g, '_').slice(0, 40);
      const task: DownloadTask = {
        id: `dl-${Date.now()}`,
        video,
        quality,
        format: isOpus ? 'OPUS' : 'MP4',
        status: 'downloading',
        progress: 4,
        totalMb,
        downloadedMb: totalMb * 0.04,
        speedMbps: 22.4,
        savedPath: `C:\\Users\\You\\Videos\\WinTube\\${safeFile}.${isOpus ? 'opus' : 'mp4'}`,
        createdAt: new Date().toISOString().slice(0, 10),
      };
      setDownloads((prev) => [task, ...prev]);
      showToast(`Downloading "${video.title}" (${quality})`);
    },
    [downloads, registerVideos, showToast]
  );

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      const target = e.target as HTMLElement | null;
      const isTyping =
        target &&
        (target.tagName === 'INPUT' ||
          target.tagName === 'TEXTAREA' ||
          target.isContentEditable);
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
        if (showShortcuts) setShowShortcuts(false);
        else if (playlistModalVideo) setPlaylistModalVideo(null);
        else if (playerMode === 'cinema') {
          setPlayerMode('hidden');
          setIsPlaying(false);
        } else if (activeChannelName) {
          setActiveChannelName(null);
        }
        return;
      }
      if (e.key >= '1' && e.key <= '5') {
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
        return;
      }
      if (!activeVideo || playerMode === 'hidden') return;

      if (e.key === ' ' || e.key.toLowerCase() === 'k') {
        e.preventDefault();
        setIsPlaying((p) => !p);
      } else if (e.key.toLowerCase() === 'j') {
        setCurrentTime((t) => Math.max(0, t - 10));
      } else if (e.key.toLowerCase() === 'l') {
        setCurrentTime((t) => Math.min(activeVideo.durationSeconds || 600, t + 10));
      } else if (e.key.toLowerCase() === 'm') {
        setIsMuted((m) => !m);
      } else if (e.key.toLowerCase() === 'p') {
        setPlayerMode((m) => (m === 'cinema' ? 'pip' : 'cinema'));
      }
    };

    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [activeVideo, playerMode, showShortcuts, playlistModalVideo, activeChannelName]);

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

  const handleResetAlgorithmCache = useCallback(() => {
    setWatchHistory([]);
    setIsPersonalizedFeed(false);
    setTopic('for-you');
    try {
      localStorage.removeItem(STORAGE_KEYS.history);
    } catch {
      // ignore
    }
    setSettingsStatus('Algorithm cache reset to default suggestions.');
    showToast('Algorithm cache reset — suggestions restored to default');
    if (!offlineMode) {
      void fetchHomeFeed('for-you', []);
    }
  }, [fetchHomeFeed, offlineMode, showToast]);

  const handleClearMediaCache = useCallback(() => {
    setKnownVideos([]);
    setSettingsStatus('Media & metadata cache cleared.');
    showToast('Media cache cleared & feed refreshed');
    if (!offlineMode) {
      void fetchHomeFeed(topic, watchHistory);
    }
  }, [fetchHomeFeed, offlineMode, showToast, topic, watchHistory]);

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

      {/* Full-Bleed Dynamic Workspace (Navigation handled exclusively by the iOS-style floating dock) */}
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
                ambientMode={ambientMode}
                queue={playQueue}
                onTogglePlay={() => setIsPlaying((p) => !p)}
                onToggleMute={() => setIsMuted((m) => !m)}
                onChangeSpeed={setPlaybackRate}
                onSeekRelative={(delta) =>
                  setCurrentTime((t) =>
                    Math.min(activeVideo.durationSeconds || 600, Math.max(0, t + delta))
                  )
                }
                onSeekAbsolute={(sec) => setCurrentTime(sec)}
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
                onPlayFromQueue={(v) => handlePlayVideo(v)}
                onOpenChannel={handleOpenChannel}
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
                onBack={() => setActiveChannelName(null)}
                onPlayVideo={(v, q) => handlePlayVideo(v, q)}
                onDownloadVideo={handleEnqueueDownload}
                onAddToPlaylist={(v) => {
                  registerVideos([v]);
                  setPlaylistModalVideo(v);
                }}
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
                  videos={homeVideos}
                  loading={loadingHome}
                  error={homeError}
                  topic={topic}
                  isPersonalized={isPersonalizedFeed}
                  watchedCount={watchHistory.length}
                  offlineVideos={offlineVideos}
                  offlineMode={offlineMode}
                  onSelectTopic={setTopic}
                  onRefresh={() => void fetchHomeFeed(topic, watchHistory)}
                  onClearHistory={handleResetAlgorithmCache}
                  onPlayVideo={(v) => handlePlayVideo(v, offlineMode ? offlineVideos : homeVideos)}
                  onDownloadVideo={handleEnqueueDownload}
                  onAddToPlaylist={(v) => {
                    registerVideos([v]);
                    setPlaylistModalVideo(v);
                  }}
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
                  onPlayVideo={(v) => handlePlayVideo(v)}
                  onDownloadVideo={handleEnqueueDownload}
                  onAddToPlaylist={(v) => {
                    registerVideos([v]);
                    setPlaylistModalVideo(v);
                  }}
                  onOpenChannel={handleOpenChannel}
                />
              )}

              {activeView === 'playlists' && (
                <PlaylistsView
                  playlists={playlists}
                  videoLookup={videoLookup}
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
                  onPlayVideo={(v) => handlePlayVideo(v)}
                />
              )}

              {activeView === 'downloads' && (
                <DownloadsView
                  downloads={downloads}
                  onTogglePause={(id) => {
                    setDownloads((prev) =>
                      prev.map((d) =>
                        d.id === id
                          ? { ...d, status: d.status === 'paused' ? 'downloading' : 'paused' }
                          : d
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
                  ambientMode={ambientMode}
                  onToggleAmbientMode={() => setAmbientMode((a) => !a)}
                  watchedCount={watchHistory.length}
                  onResetAlgorithmCache={handleResetAlgorithmCache}
                  onClearMediaCache={handleClearMediaCache}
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
        onOpenShortcuts={() => setShowShortcuts(true)}
        folded={dockFolded}
        onUnfold={() => setDockFolded(false)}
      />

      <AnimatePresence>
        {playerMode === 'pip' && activeVideo && (
          <FloatingPipWindow
            video={activeVideo}
            isPlaying={isPlaying}
            currentTime={currentTime}
            offlineMode={offlineMode}
            onTogglePlay={() => setIsPlaying((p) => !p)}
            onExpand={() => setPlayerMode('cinema')}
            onClose={() => {
              setPlayerMode('hidden');
              setIsPlaying(false);
            }}
          />
        )}
      </AnimatePresence>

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
