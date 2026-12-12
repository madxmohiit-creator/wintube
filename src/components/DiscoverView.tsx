import { useState } from 'react';
import { Download, Plus, RefreshCw, Search, Trash2, WifiOff } from 'lucide-react';
import type { VideoItem } from '../types';

interface DiscoverViewProps {
  videos: VideoItem[];
  loading: boolean;
  error: string | null;
  topic: string;
  isPersonalized: boolean;
  watchedCount: number;
  offlineVideos: VideoItem[];
  offlineMode: boolean;
  onSelectTopic: (topic: string) => void;
  onRefresh: () => void;
  onClearHistory: () => void;
  onPlayVideo: (video: VideoItem) => void;
  onDownloadVideo: (video: VideoItem) => void;
  onAddToPlaylist: (video: VideoItem) => void;
  onQuickSearch: (query: string) => void;
  onOpenChannel: (channelName: string) => void;
}

const TOPICS = [
  { id: 'for-you', label: 'For You' },
  { id: 'music', label: 'Music' },
  { id: 'gaming', label: 'Gaming' },
  { id: 'technology', label: 'Technology' },
  { id: 'documentary 4k', label: '4K Cinema' },
  { id: 'podcasts', label: 'Podcasts' },
];

export function DiscoverView({
  videos,
  loading,
  error,
  topic,
  isPersonalized,
  watchedCount,
  offlineVideos,
  offlineMode,
  onSelectTopic,
  onRefresh,
  onClearHistory,
  onPlayVideo,
  onDownloadVideo,
  onAddToPlaylist,
  onQuickSearch,
  onOpenChannel,
}: DiscoverViewProps) {
  const [searchInput, setSearchInput] = useState('');
  const displayed = offlineMode ? offlineVideos : videos;
  const offlineSet = new Set(offlineVideos.map((v) => v.id));

  const handleSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    if (searchInput.trim()) {
      onQuickSearch(searchInput.trim());
    }
  };

  return (
    <div className="space-y-5 pb-8">
      {/* Compact Feed Controls & Search */}
      <div className="flex flex-col gap-3 lg:flex-row lg:items-center lg:justify-between">
        <div className="flex items-center gap-1.5 overflow-x-auto rail-scroll pb-1 lg:pb-0">
          {!offlineMode ? (
            <>
              {TOPICS.map((t) => {
                const active = topic === t.id;
                return (
                  <button
                    key={t.id}
                    type="button"
                    onClick={() => onSelectTopic(t.id)}
                    className={`rounded-xl px-3.5 py-1.5 text-xs font-medium transition-colors whitespace-nowrap shrink-0 cursor-pointer ${
                      active
                        ? 'text-white'
                        : 'bg-white/5 text-slate-300 hover:bg-white/10 hover:text-white'
                    }`}
                    style={active ? { backgroundColor: 'var(--at-accent)' } : undefined}
                  >
                    {t.label}
                  </button>
                );
              })}
              {isPersonalized && watchedCount > 0 && (
                <button
                  type="button"
                  onClick={onClearHistory}
                  className="ml-1 inline-flex items-center gap-1.5 rounded-xl bg-white/5 px-3 py-1.5 text-[11px] text-slate-400 hover:bg-white/10 hover:text-white transition-colors whitespace-nowrap shrink-0 cursor-pointer"
                  title="Reset personalized watch-history recommendations"
                >
                  <Trash2 className="h-3 w-3" />
                  Reset Feed
                </button>
              )}
            </>
          ) : (
            <span className="inline-flex items-center gap-2 text-xs font-medium text-amber-300">
              <WifiOff className="h-4 w-4" />
              Offline Library ({offlineVideos.length})
            </span>
          )}
        </div>

        <div className="flex items-center gap-2">
          <form onSubmit={handleSubmit} className="relative flex-1 sm:w-80">
            <Search className="pointer-events-none absolute left-3.5 top-1/2 h-4 w-4 -translate-y-1/2 text-slate-400" />
            <input
              type="text"
              value={searchInput}
              onChange={(e) => setSearchInput(e.target.value)}
              placeholder="Search YouTube..."
              className="glass-panel w-full rounded-xl py-2 pl-10 pr-4 text-xs text-white placeholder:text-slate-400 focus:border-white/25 focus:outline-none"
            />
          </form>

          {!offlineMode && (
            <button
              type="button"
              onClick={onRefresh}
              className="glass-panel rounded-xl p-2 text-slate-300 hover:text-white hover:bg-white/10 transition-colors cursor-pointer"
              title="Refresh recommendations"
              aria-label="Refresh recommendations"
            >
              <RefreshCw className={`h-4 w-4 ${loading ? 'animate-spin' : ''}`} />
            </button>
          )}
        </div>
      </div>

      {/* Dynamic Edge-to-Edge Video Grid */}
      {loading && displayed.length === 0 ? (
        <div className="grid grid-cols-[repeat(auto-fill,minmax(285px,1fr))] gap-5">
          {Array.from({ length: 12 }).map((_, i) => (
            <div key={i} className="glass-panel overflow-hidden rounded-2xl animate-pulse">
              <div className="aspect-video bg-white/5" />
              <div className="space-y-2.5 p-3.5">
                <div className="h-4 w-5/6 rounded bg-white/10" />
                <div className="h-3 w-1/2 rounded bg-white/5" />
              </div>
            </div>
          ))}
        </div>
      ) : displayed.length === 0 ? (
        <div className="glass-panel flex flex-col items-center justify-center rounded-2xl px-6 py-20 text-center">
          <p className="font-display text-base font-semibold text-white">
            {offlineMode
              ? 'No offline videos saved yet'
              : error || 'No videos loaded from YouTube'}
          </p>
          <p className="mt-1.5 max-w-md text-xs text-slate-400">
            {offlineMode
              ? 'Switch back to Online mode and download any video to watch it offline.'
              : 'Try refreshing or searching for any video above.'}
          </p>
          {!offlineMode && (
            <button
              type="button"
              onClick={onRefresh}
              className="mt-4 rounded-xl px-4 py-2 text-xs font-semibold text-white cursor-pointer"
              style={{ backgroundColor: 'var(--at-accent)' }}
            >
              Retry Feed
            </button>
          )}
        </div>
      ) : (
        <div className="grid grid-cols-[repeat(auto-fill,minmax(285px,1fr))] gap-5">
          {displayed.map((video) => {
            const isOffline = offlineSet.has(video.id);
            return (
              <article
                key={video.id}
                className="group glass-panel flex flex-col overflow-hidden rounded-2xl transition-transform duration-150 hover:-translate-y-0.5"
              >
                <button
                  type="button"
                  onClick={() => onPlayVideo(video)}
                  className="relative aspect-video w-full overflow-hidden bg-slate-950 text-left cursor-pointer"
                >
                  <img
                    src={video.thumbnailUrl}
                    alt={video.title}
                    referrerPolicy="no-referrer"
                    loading="lazy"
                    className="h-full w-full object-cover transition-transform duration-300 group-hover:scale-[1.03]"
                  />
                  {video.duration && (
                    <span className="absolute bottom-2 right-2 rounded-md bg-black/80 px-1.5 py-0.5 font-mono text-[11px] tabular-nums text-white">
                      {video.duration}
                    </span>
                  )}
                  {isOffline && (
                    <span className="absolute bottom-2 left-2 rounded-md bg-emerald-950/90 px-1.5 py-0.5 text-[10px] font-medium text-emerald-300">
                      Offline
                    </span>
                  )}
                </button>

                <div className="flex flex-1 flex-col justify-between gap-2.5 p-3.5">
                  <button
                    type="button"
                    onClick={() => onPlayVideo(video)}
                    className="block text-left font-display text-sm font-semibold leading-snug text-slate-100 hover:text-white line-clamp-2 cursor-pointer"
                  >
                    {video.title}
                  </button>

                  <div className="flex items-center justify-between gap-2">
                    <div className="min-w-0 text-xs text-slate-400 truncate">
                      {video.channel ? (
                        <button
                          type="button"
                          onClick={() => onOpenChannel(video.channel)}
                          className="text-slate-300 hover:text-white hover:underline cursor-pointer"
                          title={`Open ${video.channel} channel in-app`}
                        >
                          {video.channel}
                        </button>
                      ) : null}
                      {video.views && (
                        <>
                          <span aria-hidden="true"> · </span>
                          <span className="tabular-nums">{video.views}</span>
                        </>
                      )}
                    </div>

                    <div className="flex items-center gap-1 shrink-0">
                      <button
                        type="button"
                        onClick={() => onAddToPlaylist(video)}
                        className="rounded-lg bg-white/5 p-1.5 text-slate-300 hover:bg-white/15 hover:text-white cursor-pointer"
                        title="Add to playlist"
                        aria-label={`Add ${video.title} to playlist`}
                      >
                        <Plus className="h-3.5 w-3.5" />
                      </button>
                      <button
                        type="button"
                        onClick={() => onDownloadVideo(video)}
                        className="rounded-lg bg-white/5 p-1.5 text-slate-300 hover:bg-white/15 hover:text-white cursor-pointer"
                        title="Download"
                        aria-label={`Download ${video.title}`}
                      >
                        <Download className="h-3.5 w-3.5" />
                      </button>
                    </div>
                  </div>
                </div>
              </article>
            );
          })}
        </div>
      )}
    </div>
  );
}
