import { useState } from 'react';
import { Bookmark, Clipboard, Clock, EyeOff, ListPlus, RefreshCw, Search, WifiOff } from 'lucide-react';
import type { VideoItem } from '../types';
import { HoldSlideDownloadButton } from './HoldSlideDownloadButton';

interface DiscoverViewProps {
  videos: VideoItem[];
  loading: boolean;
  error: string | null;
  topic: string;
  offlineVideos: VideoItem[];
  offlineMode: boolean;
  watchLaterEnabled: boolean;
  watchLaterIds: Set<string>;
  hideWatchedEnabled: boolean;
  hiddenCount: number;
  onToggleWatchLater: (video: VideoItem) => void;
  onToggleHideWatched: () => void;
  onCardContextMenu: (e: React.MouseEvent, video: VideoItem) => void;
  onSelectTopic: (topic: string) => void;
  onRefresh: () => void;
  onPlayVideo: (video: VideoItem) => void;
  onDownloadVideo: (video: VideoItem, quality: string) => void;
  onAddToPlaylist: (video: VideoItem) => void;
  onAddToQueue: (video: VideoItem) => void;
  onPasteLink: () => void;
  onQuickSearch: (query: string) => void;
  onOpenChannel: (channelName: string) => void;
}

const TOPICS = [
  { id: 'for-you', label: 'For You' },
  { id: 'subscriptions', label: 'Subscriptions' },
  { id: 'history', label: 'History' },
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
  offlineVideos,
  offlineMode,
  watchLaterEnabled,
  watchLaterIds,
  hideWatchedEnabled,
  hiddenCount,
  onToggleWatchLater,
  onToggleHideWatched,
  onCardContextMenu,
  onSelectTopic,
  onRefresh,
  onPlayVideo,
  onDownloadVideo,
  onAddToPlaylist,
  onAddToQueue,
  onPasteLink,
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

  const emptyMessage = offlineMode
    ? 'No offline videos saved yet'
    : topic === 'subscriptions'
      ? 'No local subscriptions yet. Click + Subscribe on any channel or video to build your private feed.'
      : topic === 'history'
        ? 'Your local watch history is empty. Watch any video to see it here.'
        : error || 'Unable to load feed. Check your connection or click Retry Feed.';

  return (
    <div className="space-y-4 pb-8">
      {/* Unified Home Bar matching native app.slint */}
      <div className="flex flex-col gap-3 lg:flex-row lg:items-center lg:justify-between">
        <div className="flex items-center gap-1.5 overflow-x-auto rail-scroll pb-1 lg:pb-0">
          {!offlineMode ? (
            TOPICS.map((t) => {
              const active = topic === t.id;
              return (
                <button
                  key={t.id}
                  type="button"
                  onClick={() => onSelectTopic(t.id)}
                  className={`rounded-[10px] border px-3 py-1.5 text-xs font-semibold transition-colors whitespace-nowrap shrink-0 cursor-pointer ${
                    active
                      ? 'text-white'
                      : 'glass-panel text-slate-300 hover:bg-white/10 hover:text-white'
                  }`}
                  style={
                    active
                      ? { backgroundColor: 'var(--at-accent)', borderColor: 'var(--at-accent)' }
                      : undefined
                  }
                >
                  {t.label}
                </button>
              );
            })
          ) : (
            <span className="inline-flex items-center gap-2 text-xs font-medium text-amber-300">
              <WifiOff className="h-4 w-4" />
              Offline Library ({offlineVideos.length})
            </span>
          )}
        </div>

        <div className="flex items-center gap-2">
          <form onSubmit={handleSubmit} className="relative flex-1 sm:w-56">
            <Search className="pointer-events-none absolute left-3 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-slate-400" />
            <input
              type="text"
              value={searchInput}
              onChange={(e) => setSearchInput(e.target.value)}
              placeholder="Search YouTube..."
              className="glass-panel w-full rounded-[10px] py-2 pl-8 pr-3 text-xs text-white placeholder:text-slate-400 focus:border-white/25 focus:outline-none"
            />
          </form>

          {!offlineMode && (
            <>
              {topic !== 'history' && (
                <button
                  type="button"
                  onClick={onToggleHideWatched}
                  className={`glass-panel inline-flex items-center gap-1 rounded-[10px] border px-2.5 py-2 text-[11px] font-semibold transition-colors cursor-pointer shrink-0 ${
                    hideWatchedEnabled ? 'text-white' : 'text-slate-300 hover:bg-white/10 hover:text-white'
                  }`}
                  style={
                    hideWatchedEnabled
                      ? { backgroundColor: 'var(--at-accent-soft)', borderColor: 'var(--at-accent)' }
                      : undefined
                  }
                  title={hideWatchedEnabled ? 'Showing unwatched only (click to show all)' : 'Hide already-watched videos'}
                >
                  <EyeOff className="h-3.5 w-3.5" />
                  {hiddenCount > 0 && <span className="font-mono tabular-nums">{hiddenCount}</span>}
                </button>
              )}

              <button
                type="button"
                onClick={onPasteLink}
                className="glass-panel rounded-[10px] p-2 text-slate-300 hover:text-white hover:bg-white/10 transition-colors cursor-pointer"
                title="Paste YouTube Link (Ctrl+V)"
                aria-label="Paste YouTube Link"
              >
                <Clipboard className="h-4 w-4" />
              </button>

              <button
                type="button"
                onClick={onRefresh}
                className="glass-panel rounded-[10px] p-2 text-slate-300 hover:text-white hover:bg-white/10 transition-colors cursor-pointer"
                title="Refresh feed"
                aria-label="Refresh feed"
              >
                <RefreshCw className={`h-4 w-4 ${loading ? 'animate-spin' : ''}`} />
              </button>
            </>
          )}
        </div>
      </div>

      {/* Dynamic Responsive Video Grid */}
      {loading && displayed.length === 0 ? (
        <div className="grid grid-cols-[repeat(auto-fill,minmax(265px,1fr))] gap-4">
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
          <p className="max-w-lg text-sm font-medium text-slate-200">{emptyMessage}</p>
          {!offlineMode && topic !== 'subscriptions' && topic !== 'history' && (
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
        <div className="grid grid-cols-[repeat(auto-fill,minmax(265px,1fr))] gap-4">
          {displayed.map((video) => {
            const isOffline = offlineSet.has(video.id);
            const inWatchLater = watchLaterIds.has(video.id);
            return (
              <article
                key={video.id}
                onContextMenu={(e) => onCardContextMenu(e, video)}
                className="group glass-panel flex flex-col overflow-hidden rounded-2xl transition-all duration-150 hover:-translate-y-0.5 hover:shadow-xl"
              >
                <div className="relative aspect-video w-full overflow-hidden bg-slate-950">
                  <button
                    type="button"
                    onClick={() => onPlayVideo(video)}
                    className="h-full w-full text-left cursor-pointer"
                  >
                    <img
                      src={video.thumbnailUrl}
                      alt={video.title}
                      referrerPolicy="no-referrer"
                      loading="lazy"
                      className="h-full w-full object-cover transition-transform duration-300 group-hover:scale-[1.04]"
                    />
                  </button>
                  {watchLaterEnabled && (
                    <button
                      type="button"
                      onClick={(e) => {
                        e.stopPropagation();
                        onToggleWatchLater(video);
                      }}
                      title={inWatchLater ? 'Remove from Watch Later' : 'Save to Watch Later'}
                      aria-label={inWatchLater ? 'Remove from Watch Later' : 'Save to Watch Later'}
                      className={`absolute top-2 right-2 flex h-7 w-7 items-center justify-center rounded-lg border backdrop-blur-md transition-opacity cursor-pointer ${
                        inWatchLater
                          ? 'opacity-100 text-white'
                          : 'opacity-0 group-hover:opacity-100 border-white/20 bg-black/70 text-slate-100 hover:bg-black/90'
                      }`}
                      style={
                        inWatchLater
                          ? { backgroundColor: 'var(--at-accent)', borderColor: 'var(--at-accent)' }
                          : undefined
                      }
                    >
                      <Clock className="h-3.5 w-3.5" />
                    </button>
                  )}
                  {video.duration && (
                    <span className="pointer-events-none absolute bottom-2 right-2 rounded-md bg-black/85 px-1.5 py-0.5 font-mono text-[11px] font-semibold tabular-nums text-white">
                      {video.duration}
                    </span>
                  )}
                  {isOffline && (
                    <span className="pointer-events-none absolute bottom-2 left-2 rounded-md bg-emerald-950/90 px-1.5 py-0.5 text-[10px] font-medium text-emerald-300">
                      Offline
                    </span>
                  )}
                </div>

                <div className="flex flex-1 flex-col justify-between gap-2.5 p-3.5">
                  <button
                    type="button"
                    onClick={() => onPlayVideo(video)}
                    className="block text-left font-display text-sm font-bold leading-snug text-slate-100 hover:text-white line-clamp-2 cursor-pointer"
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

                    {/* Native 3-Button Card Action Row: Add to Queue · Save to Playlist · Download */}
                    <div className="flex items-center gap-1.5 shrink-0">
                      <button
                        type="button"
                        onClick={() => onAddToQueue(video)}
                        className="rounded-lg border border-white/10 bg-white/[0.07] p-1.5 text-slate-200 hover:bg-white/15 hover:text-white cursor-pointer"
                        title="Add to Queue"
                        aria-label={`Add ${video.title} to queue`}
                      >
                        <ListPlus className="h-3.5 w-3.5" />
                      </button>
                      <button
                        type="button"
                        onClick={() => onAddToPlaylist(video)}
                        className="rounded-lg border border-white/10 bg-white/[0.07] p-1.5 text-slate-200 hover:bg-white/15 hover:text-white cursor-pointer"
                        title="Save to Playlist"
                        aria-label={`Save ${video.title} to playlist`}
                      >
                        <Bookmark className="h-3.5 w-3.5" />
                      </button>
                      <HoldSlideDownloadButton
                        video={video}
                        onSelectQuality={onDownloadVideo}
                        title="Download · Hold for quality"
                        className="border border-white/10 bg-white/[0.07] text-slate-200 hover:text-white"
                      />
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
