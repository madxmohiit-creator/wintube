import { useEffect, useRef, useState } from 'react';
import {
  Bookmark,
  Clipboard,
  Clock,
  Film,
  ListPlus,
  Search,
  Sparkles,
  UserRound,
  X,
} from 'lucide-react';
import type { SearchChannelItem, SearchFilter, VideoItem } from '../types';
import { HoldSlideDownloadButton } from './HoldSlideDownloadButton';

interface SearchViewProps {
  initialQuery: string;
  offlineMode: boolean;
  offlineVideos: VideoItem[];
  searchHistory: string[];
  watchLaterEnabled: boolean;
  watchLaterIds: Set<string>;
  filterVideo: (video: VideoItem) => boolean;
  onToggleWatchLater: (video: VideoItem) => void;
  onCardContextMenu: (e: React.MouseEvent, video: VideoItem) => void;
  onRecordSearch: (query: string) => void;
  onRemoveSearchHistory: (query: string) => void;
  onPasteLink: () => void;
  onPlayVideo: (video: VideoItem) => void;
  onDownloadVideo: (video: VideoItem, quality: string) => void;
  onAddToPlaylist: (video: VideoItem) => void;
  onAddToQueue: (video: VideoItem) => void;
  onOpenChannel: (channelName: string) => void;
}

const SEARCH_FILTERS: Array<{ id: SearchFilter; label: string; icon: typeof Sparkles }> = [
  { id: 'relevance', label: 'Most Relevant', icon: Sparkles },
  { id: 'latest', label: 'Latest First', icon: Clock },
  { id: 'channels', label: 'Channels', icon: UserRound },
  { id: 'shorts', label: 'Shorts', icon: Film },
];

export function SearchView({
  initialQuery,
  offlineMode,
  offlineVideos,
  searchHistory,
  watchLaterEnabled,
  watchLaterIds,
  filterVideo,
  onToggleWatchLater,
  onCardContextMenu,
  onRecordSearch,
  onRemoveSearchHistory,
  onPasteLink,
  onPlayVideo,
  onDownloadVideo,
  onAddToPlaylist,
  onAddToQueue,
  onOpenChannel,
}: SearchViewProps) {
  const [query, setQuery] = useState(initialQuery);
  const [filter, setFilter] = useState<SearchFilter>('relevance');
  const [results, setResults] = useState<VideoItem[]>([]);
  const [channelResults, setChannelResults] = useState<SearchChannelItem[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [searched, setSearched] = useState(false);
  const inputRef = useRef<HTMLInputElement>(null);

  const runSearch = async (q: string, activeFilter: SearchFilter) => {
    const trimmed = q.trim();
    if (!trimmed) {
      setResults(offlineMode ? offlineVideos : []);
      setChannelResults([]);
      setError(null);
      setSearched(false);
      return;
    }

    setSearched(true);
    onRecordSearch(trimmed);

    if (offlineMode) {
      const lower = trimmed.toLowerCase();
      setChannelResults([]);
      setResults(
        offlineVideos.filter(
          (v) =>
            v.title.toLowerCase().includes(lower) ||
            v.channel.toLowerCase().includes(lower)
        )
      );
      setError(null);
      return;
    }

    setLoading(true);
    setError(null);
    try {
      const res = await fetch(
        `/api/innertube/search?q=${encodeURIComponent(trimmed)}&filter=${encodeURIComponent(activeFilter)}`
      );
      const data = await res.json();
      if (!res.ok) {
        throw new Error(data.error || 'Search failed.');
      }
      setResults(Array.isArray(data.videos) ? data.videos : []);
      setChannelResults(Array.isArray(data.channels) ? data.channels : []);
    } catch (err) {
      setResults([]);
      setChannelResults([]);
      setError(err instanceof Error ? err.message : 'Unable to reach YouTube search.');
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    inputRef.current?.focus();
  }, []);

  useEffect(() => {
    setQuery(initialQuery);
    if (initialQuery.trim() || offlineMode) {
      void runSearch(initialQuery, filter);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [initialQuery, offlineMode]);

  const handleSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    void runSearch(query, filter);
  };

  const handleSelectFilter = (nextFilter: SearchFilter) => {
    setFilter(nextFilter);
    if (query.trim()) {
      void runSearch(query, nextFilter);
    }
  };

  const visibleResults = offlineMode ? results : results.filter(filterVideo);
  const hasAnyResults = filter === 'channels' ? channelResults.length > 0 : visibleResults.length > 0;

  return (
    <div className="space-y-4 pb-8">
      <div className="space-y-3">
        <form onSubmit={handleSubmit} className="flex flex-wrap items-center gap-2.5">
          <div className="relative flex-1 min-w-[220px]">
            <Search className="pointer-events-none absolute left-4 top-1/2 h-4 w-4 -translate-y-1/2 text-slate-400" />
            <input
              ref={inputRef}
              type="text"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder={
                offlineMode
                  ? 'Search offline downloads...'
                  : filter === 'channels'
                    ? 'Search YouTube channels...'
                    : filter === 'shorts'
                      ? 'Search YouTube Shorts...'
                      : 'Search YouTube directly...'
              }
              className="glass-panel w-full rounded-xl py-2.5 pl-11 pr-4 text-sm text-white placeholder:text-slate-400 focus:border-white/30 focus:outline-none"
            />
          </div>

          {!offlineMode && (
            <button
              type="button"
              onClick={onPasteLink}
              className="glass-panel inline-flex items-center gap-1.5 rounded-xl px-4 py-2.5 text-xs font-bold text-slate-100 hover:bg-white/10 transition-colors cursor-pointer"
              title="Paste YouTube URL or Video ID (Ctrl+V)"
            >
              <Clipboard className="h-3.5 w-3.5" />
              <span>Paste Link</span>
            </button>
          )}

          <button
            type="submit"
            className="rounded-xl px-5 py-2.5 text-xs font-bold text-white transition-opacity hover:opacity-90 cursor-pointer"
            style={{ backgroundColor: 'var(--at-accent)' }}
          >
            Search
          </button>
        </form>

        {/* Real YouTube Search Filter Tabs */}
        {!offlineMode && (
          <div className="flex flex-wrap items-center gap-2" role="tablist" aria-label="Search filters">
            {SEARCH_FILTERS.map((item) => {
              const Icon = item.icon;
              const active = filter === item.id;
              return (
                <button
                  key={item.id}
                  type="button"
                  role="tab"
                  aria-selected={active}
                  onClick={() => handleSelectFilter(item.id)}
                  className={`inline-flex items-center gap-1.5 rounded-xl px-3.5 py-2 text-xs font-semibold transition-all cursor-pointer ${
                    active
                      ? 'text-white shadow-sm'
                      : 'glass-panel text-slate-300 hover:bg-white/10 hover:text-white'
                  }`}
                  style={active ? { backgroundColor: 'var(--at-accent)' } : undefined}
                >
                  <Icon className="h-3.5 w-3.5" />
                  <span>{item.label}</span>
                </button>
              );
            })}
          </div>
        )}

        {/* Recent Local Search History Chips */}
        {!offlineMode && searchHistory.length > 0 && (
          <div className="flex flex-wrap items-center gap-2">
            <span className="text-[11px] font-semibold text-slate-400">Recent:</span>
            {searchHistory.map((hq) => (
              <div
                key={hq}
                className="glass-panel inline-flex items-center gap-1 rounded-full pl-3 pr-1.5 py-1 text-[11px] text-slate-200 hover:border-white/25"
              >
                <button
                  type="button"
                  onClick={() => {
                    setQuery(hq);
                    void runSearch(hq, filter);
                  }}
                  className="max-w-[160px] truncate hover:text-white cursor-pointer"
                >
                  {hq}
                </button>
                <button
                  type="button"
                  onClick={() => onRemoveSearchHistory(hq)}
                  className="rounded-full p-0.5 text-slate-400 hover:bg-rose-500/30 hover:text-white cursor-pointer"
                  aria-label={`Remove search "${hq}"`}
                >
                  <X className="h-3 w-3" />
                </button>
              </div>
            ))}
          </div>
        )}
      </div>

      {error && (
        <div className="glass-panel rounded-xl px-4 py-3 text-xs text-rose-300">{error}</div>
      )}

      {loading ? (
        filter === 'channels' ? (
          <div className="grid grid-cols-1 md:grid-cols-2 xl:grid-cols-3 gap-4">
            {Array.from({ length: 6 }).map((_, idx) => (
              <div key={idx} className="glass-panel flex items-center gap-4 rounded-2xl p-4 animate-pulse">
                <div className="h-14 w-14 rounded-full bg-white/10 shrink-0" />
                <div className="flex-1 space-y-2">
                  <div className="h-4 w-1/2 rounded bg-white/10" />
                  <div className="h-3 w-2/3 rounded bg-white/5" />
                </div>
              </div>
            ))}
          </div>
        ) : filter === 'shorts' ? (
          <div className="grid grid-cols-[repeat(auto-fill,minmax(190px,1fr))] gap-4">
            {Array.from({ length: 10 }).map((_, idx) => (
              <div key={idx} className="glass-panel overflow-hidden rounded-2xl animate-pulse">
                <div className="aspect-[9/16] bg-white/5" />
                <div className="space-y-2 p-3">
                  <div className="h-3.5 w-5/6 rounded bg-white/10" />
                  <div className="h-3 w-1/2 rounded bg-white/5" />
                </div>
              </div>
            ))}
          </div>
        ) : (
          <div className="grid grid-cols-[repeat(auto-fill,minmax(265px,1fr))] gap-4">
            {Array.from({ length: 12 }).map((_, idx) => (
              <div key={idx} className="glass-panel overflow-hidden rounded-2xl animate-pulse">
                <div className="aspect-video bg-white/5" />
                <div className="space-y-2.5 p-3.5">
                  <div className="h-4 w-5/6 rounded bg-white/10" />
                  <div className="h-3 w-1/2 rounded bg-white/5" />
                </div>
              </div>
            ))}
          </div>
        )
      ) : !hasAnyResults ? (
        <div className="glass-panel flex flex-col items-center justify-center rounded-2xl px-6 py-16 text-center space-y-4">
          <p className="font-display text-sm font-semibold text-slate-200">
            {searched ? 'No results found' : 'Search any YouTube video, channel, or Short above — or pick a topic:'}
          </p>
          {!searched && !offlineMode && (
            <div className="flex flex-wrap justify-center gap-2">
              {['Rust Programming', 'Lofi Beats', '4K HDR Nature', 'Gaming Highlights', 'Tech Reviews'].map(
                (chip) => (
                  <button
                    key={chip}
                    type="button"
                    onClick={() => {
                      setQuery(chip);
                      void runSearch(chip, filter);
                    }}
                    className="glass-panel rounded-full px-3.5 py-1.5 text-xs font-medium text-slate-200 hover:bg-white/15 cursor-pointer"
                  >
                    {chip}
                  </button>
                )
              )}
            </div>
          )}
        </div>
      ) : filter === 'channels' ? (
        <div className="grid grid-cols-1 md:grid-cols-2 xl:grid-cols-3 gap-4">
          {channelResults.map((ch) => (
            <button
              key={ch.id || ch.name}
              type="button"
              onClick={() => onOpenChannel(ch.id || ch.name)}
              className="group glass-panel flex items-center gap-4 rounded-2xl p-4 text-left transition-all hover:-translate-y-0.5 hover:bg-white/10 cursor-pointer"
            >
              {ch.avatarUrl ? (
                <img
                  src={ch.avatarUrl}
                  alt={ch.name}
                  referrerPolicy="no-referrer"
                  loading="lazy"
                  className="h-14 w-14 rounded-full object-cover bg-slate-900 border border-white/15 shrink-0"
                />
              ) : (
                <div className="flex h-14 w-14 items-center justify-center rounded-full bg-white/10 text-slate-300 shrink-0">
                  <UserRound className="h-6 w-6" />
                </div>
              )}

              <div className="min-w-0 flex-1 space-y-1">
                <p className="font-display text-sm font-bold text-white truncate group-hover:underline">
                  {ch.name}
                </p>
                <div className="flex flex-wrap items-center gap-1.5 text-xs text-slate-400">
                  {ch.handle && <span className="truncate">{ch.handle}</span>}
                  {ch.handle && ch.subscribers && <span aria-hidden="true">·</span>}
                  {ch.subscribers && <span className="tabular-nums">{ch.subscribers}</span>}
                </div>
                {ch.description && (
                  <p className="text-xs text-slate-400 line-clamp-2 leading-relaxed">
                    {ch.description}
                  </p>
                )}
              </div>
            </button>
          ))}
        </div>
      ) : filter === 'shorts' ? (
        <div className="grid grid-cols-[repeat(auto-fill,minmax(190px,1fr))] gap-4">
          {visibleResults.map((short) => (
            <article
              key={short.id}
              onContextMenu={(e) => onCardContextMenu(e, short)}
              className="group glass-panel flex flex-col overflow-hidden rounded-2xl transition-transform duration-150 hover:-translate-y-0.5"
            >
              <button
                type="button"
                onClick={() => onPlayVideo(short)}
                className="relative aspect-[9/16] w-full overflow-hidden bg-slate-950 text-left cursor-pointer"
              >
                <img
                  src={short.thumbnailUrl}
                  alt={short.title}
                  referrerPolicy="no-referrer"
                  loading="lazy"
                  className="h-full w-full object-cover transition-transform duration-300 group-hover:scale-[1.03]"
                />
                <span
                  className="absolute top-2.5 left-2.5 rounded-md px-1.5 py-0.5 font-mono text-[10px] font-bold uppercase tracking-wider text-white shadow"
                  style={{ backgroundColor: 'var(--at-accent)' }}
                >
                  Short
                </span>
                <div className="pointer-events-none absolute inset-x-0 bottom-0 h-20 bg-gradient-to-t from-black/85 via-black/40 to-transparent" />
                <div className="absolute inset-x-2.5 bottom-2.5 space-y-1">
                  <p className="font-display text-xs font-semibold leading-snug text-white line-clamp-2">
                    {short.title}
                  </p>
                  {short.views && (
                    <p className="text-[11px] text-slate-300 tabular-nums">{short.views}</p>
                  )}
                </div>
              </button>
            </article>
          ))}
        </div>
      ) : (
        <div className="grid grid-cols-[repeat(auto-fill,minmax(265px,1fr))] gap-4">
          {visibleResults.map((video) => {
            const inWatchLater = watchLaterIds.has(video.id);
            return (
              <article
                key={video.id}
                onContextMenu={(e) => onCardContextMenu(e, video)}
                className="group glass-panel flex flex-col overflow-hidden rounded-2xl transition-transform duration-150 hover:-translate-y-0.5"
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
                    <span className="pointer-events-none absolute bottom-2 right-2 rounded-md bg-black/85 px-1.5 py-0.5 font-mono text-[11px] tabular-nums text-white">
                      {video.duration}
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

                  <div className="flex items-center gap-1.5 shrink-0">
                    <button
                      type="button"
                      onClick={() => onAddToQueue(video)}
                      className="rounded-lg border border-white/10 bg-white/[0.07] p-1.5 text-slate-200 hover:bg-white/15 hover:text-white cursor-pointer"
                      title="Add to Queue"
                    >
                      <ListPlus className="h-3.5 w-3.5" />
                    </button>
                    <button
                      type="button"
                      onClick={() => onAddToPlaylist(video)}
                      className="rounded-lg border border-white/10 bg-white/[0.07] p-1.5 text-slate-200 hover:bg-white/15 hover:text-white cursor-pointer"
                      title="Save to Playlist"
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
