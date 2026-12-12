import { useEffect, useRef, useState } from 'react';
import {
  Clock,
  Download,
  Film,
  Plus,
  Search,
  Sparkles,
  UserRound,
} from 'lucide-react';
import type { SearchChannelItem, SearchFilter, VideoItem } from '../types';

interface SearchViewProps {
  initialQuery: string;
  offlineMode: boolean;
  offlineVideos: VideoItem[];
  onPlayVideo: (video: VideoItem) => void;
  onDownloadVideo: (video: VideoItem) => void;
  onAddToPlaylist: (video: VideoItem) => void;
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
  onPlayVideo,
  onDownloadVideo,
  onAddToPlaylist,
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

  const hasAnyResults = filter === 'channels' ? channelResults.length > 0 : results.length > 0;

  return (
    <div className="space-y-5 pb-8">
      <div className="space-y-3">
        <form onSubmit={handleSubmit} className="relative max-w-2xl">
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
                    : 'Search YouTube...'
            }
            className="glass-panel w-full rounded-2xl py-3 pl-11 pr-24 text-sm text-white placeholder:text-slate-400 focus:border-white/30 focus:outline-none"
          />
          <button
            type="submit"
            className="absolute right-2 top-1/2 -translate-y-1/2 rounded-xl px-4 py-1.5 text-xs font-semibold text-white transition-opacity hover:opacity-90 cursor-pointer"
            style={{ backgroundColor: 'var(--at-accent)' }}
          >
            Search
          </button>
        </form>

        {/* Real YouTube Search Filters */}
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
                  style={
                    active
                      ? { backgroundColor: 'var(--at-accent)' }
                      : undefined
                  }
                >
                  <Icon className="h-3.5 w-3.5" />
                  <span>{item.label}</span>
                </button>
              );
            })}
          </div>
        )}
      </div>

      {error && (
        <div className="glass-panel rounded-xl px-4 py-3 text-xs text-rose-300">{error}</div>
      )}

      {loading ? (
        filter === 'channels' ? (
          <div className="grid grid-cols-1 md:grid-cols-2 xl:grid-cols-3 gap-4">
            {Array.from({ length: 9 }).map((_, idx) => (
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
            {Array.from({ length: 12 }).map((_, idx) => (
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
          <div className="grid grid-cols-[repeat(auto-fill,minmax(285px,1fr))] gap-5">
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
        <div className="glass-panel flex flex-col items-center justify-center rounded-2xl px-6 py-20 text-center">
          <p className="font-display text-base font-semibold text-white">
            {searched ? 'No results found' : 'Search YouTube directly'}
          </p>
          <p className="mt-1 text-xs text-slate-400">
            {searched
              ? 'Try another keyword or switch filters above.'
              : 'Choose Most Relevant, Latest First, Channels, or Shorts above.'}
          </p>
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
                  className="h-16 w-16 rounded-full object-cover bg-slate-900 border border-white/15 shrink-0"
                />
              ) : (
                <div className="flex h-16 w-16 items-center justify-center rounded-full bg-white/10 text-slate-300 shrink-0">
                  <UserRound className="h-7 w-7" />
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
          {results.map((short) => (
            <article
              key={short.id}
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
        <div className="grid grid-cols-[repeat(auto-fill,minmax(285px,1fr))] gap-5">
          {results.map((video) => (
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
                    {video.publishedText && (
                      <>
                        <span aria-hidden="true"> · </span>
                        <span>{video.publishedText}</span>
                      </>
                    )}
                  </div>

                  <div className="flex items-center gap-1 shrink-0">
                    <button
                      type="button"
                      onClick={() => onAddToPlaylist(video)}
                      className="rounded-lg bg-white/5 p-1.5 text-slate-300 hover:bg-white/15 hover:text-white cursor-pointer"
                      title="Add to playlist"
                    >
                      <Plus className="h-3.5 w-3.5" />
                    </button>
                    <button
                      type="button"
                      onClick={() => onDownloadVideo(video)}
                      className="rounded-lg bg-white/5 p-1.5 text-slate-300 hover:bg-white/15 hover:text-white cursor-pointer"
                      title="Download"
                    >
                      <Download className="h-3.5 w-3.5" />
                    </button>
                  </div>
                </div>
              </div>
            </article>
          ))}
        </div>
      )}
    </div>
  );
}
