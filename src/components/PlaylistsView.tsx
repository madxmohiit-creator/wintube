import { useMemo, useState } from 'react';
import {
  ArrowDown,
  ArrowUp,
  Check,
  Download,
  Edit3,
  FolderPlus,
  ListVideo,
  Music2,
  Play,
  Search,
  Shuffle,
  Trash2,
  X,
} from 'lucide-react';
import type { Playlist, VideoItem } from '../types';

interface PlaylistsViewProps {
  playlists: Playlist[];
  videoLookup: Map<string, VideoItem>;
  playlistToolsEnabled: boolean;
  onCreatePlaylist: (name: string, description: string) => void;
  onRenamePlaylist: (id: string, name: string) => void;
  onDeletePlaylist: (id: string) => void;
  onRemoveVideo: (playlistId: string, videoId: string) => void;
  onReorderVideo: (playlistId: string, videoId: string, direction: 'up' | 'down') => void;
  onPlayPlaylist: (videos: VideoItem[]) => void;
  onBatchDownloadPlaylist: (videos: VideoItem[], audioOnly: boolean) => void;
  onPlayVideo: (video: VideoItem) => void;
}

export function PlaylistsView({
  playlists,
  videoLookup,
  playlistToolsEnabled,
  onCreatePlaylist,
  onRenamePlaylist,
  onDeletePlaylist,
  onRemoveVideo,
  onReorderVideo,
  onPlayPlaylist,
  onBatchDownloadPlaylist,
  onPlayVideo,
}: PlaylistsViewProps) {
  const [selectedId, setSelectedId] = useState<string>(playlists[0]?.id ?? '');
  const [newName, setNewName] = useState('');
  const [newDesc, setNewDesc] = useState('');
  const [editingId, setEditingId] = useState<string | null>(null);
  const [editValue, setEditValue] = useState('');
  const [filterText, setFilterText] = useState('');
  const [sortBy, setSortBy] = useState<'manual' | 'az' | 'shortest' | 'reverse'>('manual');

  const activePlaylist =
    playlists.find((p) => p.id === selectedId) ?? playlists[0] ?? null;

  const activeVideos = useMemo(() => {
    const raw = activePlaylist
      ? activePlaylist.videoIds
          .map((id) => videoLookup.get(id))
          .filter((v): v is VideoItem => Boolean(v))
      : [];
    if (!playlistToolsEnabled) return raw;

    const q = filterText.trim().toLowerCase();
    const filtered = q
      ? raw.filter(
          (v) =>
            v.title.toLowerCase().includes(q) || v.channel.toLowerCase().includes(q)
        )
      : raw;

    if (sortBy === 'az') {
      return [...filtered].sort((a, b) => a.title.localeCompare(b.title));
    }
    if (sortBy === 'shortest') {
      return [...filtered].sort(
        (a, b) => (a.durationSeconds || 0) - (b.durationSeconds || 0)
      );
    }
    if (sortBy === 'reverse') {
      return [...filtered].reverse();
    }
    return filtered;
  }, [activePlaylist, videoLookup, playlistToolsEnabled, filterText, sortBy]);

  const handleShufflePlay = () => {
    if (activeVideos.length === 0) return;
    const shuffled = [...activeVideos];
    for (let i = shuffled.length - 1; i > 0; i--) {
      const j = Math.floor(Math.random() * (i + 1));
      [shuffled[i], shuffled[j]] = [shuffled[j], shuffled[i]];
    }
    onPlayPlaylist(shuffled);
  };

  const handleCreate = (e: React.FormEvent) => {
    e.preventDefault();
    if (!newName.trim()) return;
    onCreatePlaylist(newName.trim(), newDesc.trim() || 'Custom desktop collection');
    setNewName('');
    setNewDesc('');
  };

  return (
    <div className="space-y-8 pb-8">
      <div className="flex flex-col gap-4 md:flex-row md:items-end md:justify-between">
        <div>
          <h1 className="font-display text-2xl font-bold tracking-tight text-white">
            Custom Playlists
          </h1>
          <p className="mt-1 text-sm text-slate-400">
            Local collections stored persistently for instant offline queuing and sequential playback.
          </p>
        </div>

        <form onSubmit={handleCreate} className="flex flex-wrap items-center gap-2">
          <input
            type="text"
            value={newName}
            onChange={(e) => setNewName(e.target.value)}
            placeholder="Create a new local playlist..."
            className="glass-panel rounded-xl px-3.5 py-2 text-xs text-white placeholder:text-slate-400 focus:border-white/25 focus:outline-none w-52"
          />
          <input
            type="text"
            value={newDesc}
            onChange={(e) => setNewDesc(e.target.value)}
            placeholder="Short note (optional)"
            className="glass-panel rounded-xl px-3.5 py-2 text-xs text-white placeholder:text-slate-400 focus:border-white/25 focus:outline-none w-44 hidden sm:block"
          />
          <button
            type="submit"
            className="inline-flex items-center gap-1.5 rounded-xl px-4 py-2 text-xs font-semibold text-white cursor-pointer whitespace-nowrap"
            style={{ backgroundColor: 'var(--at-accent)' }}
          >
            <FolderPlus className="h-3.5 w-3.5" />
            <span>Create Playlist</span>
          </button>
        </form>
      </div>

      <div className="grid grid-cols-1 gap-6 lg:grid-cols-[320px_minmax(0,1fr)]">
        {/* Left Sidebar: Playlist List */}
        <div className="space-y-2.5">
          {playlists.length === 0 ? (
            <div className="glass-panel rounded-2xl p-6 text-center text-xs text-slate-400">
              No playlists yet. Create one above to organize your streams.
            </div>
          ) : (
            playlists.map((pl) => {
              const isSelected = activePlaylist?.id === pl.id;
              const isEditing = editingId === pl.id;
              return (
                <div
                  key={pl.id}
                  className={`glass-panel rounded-2xl p-4 transition-colors ${
                    isSelected ? 'border-white/25' : 'hover:border-white/15'
                  }`}
                  style={isSelected ? { backgroundColor: 'var(--at-accent-soft)' } : undefined}
                >
                  {isEditing ? (
                    <div className="flex items-center gap-2">
                      <input
                        type="text"
                        value={editValue}
                        onChange={(e) => setEditValue(e.target.value)}
                        className="flex-1 rounded-lg bg-black/40 px-2.5 py-1.5 text-xs text-white focus:outline-none"
                        autoFocus
                      />
                      <button
                        type="button"
                        onClick={() => {
                          if (editValue.trim()) {
                            onRenamePlaylist(pl.id, editValue.trim());
                          }
                          setEditingId(null);
                        }}
                        className="rounded-lg bg-white/15 p-1.5 text-white cursor-pointer"
                        aria-label="Save playlist name"
                      >
                        <Check className="h-3.5 w-3.5" />
                      </button>
                      <button
                        type="button"
                        onClick={() => setEditingId(null)}
                        className="rounded-lg bg-white/5 p-1.5 text-slate-300 cursor-pointer"
                        aria-label="Cancel rename"
                      >
                        <X className="h-3.5 w-3.5" />
                      </button>
                    </div>
                  ) : (
                    <div className="flex items-start justify-between gap-2">
                      <button
                        type="button"
                        onClick={() => setSelectedId(pl.id)}
                        className="min-w-0 flex-1 text-left cursor-pointer"
                      >
                        <div className="font-display text-sm font-semibold text-white truncate">
                          {pl.name}
                        </div>
                        <div className="mt-1 text-xs text-slate-400 line-clamp-1">
                          {pl.description || 'Local collection'}
                        </div>
                        <div className="mt-2 font-mono text-[11px] tabular-nums text-slate-400">
                          {pl.videoIds.length} videos · Created {pl.createdAt}
                        </div>
                      </button>

                      <div className="flex items-center gap-1 shrink-0">
                        <button
                          type="button"
                          onClick={() => {
                            setEditingId(pl.id);
                            setEditValue(pl.name);
                          }}
                          className="rounded-lg p-1.5 text-slate-400 hover:bg-white/10 hover:text-white cursor-pointer"
                          title="Rename playlist"
                          aria-label={`Rename ${pl.name}`}
                        >
                          <Edit3 className="h-3.5 w-3.5" />
                        </button>
                        <button
                          type="button"
                          onClick={() => onDeletePlaylist(pl.id)}
                          className="rounded-lg p-1.5 text-slate-400 hover:bg-white/10 hover:text-rose-400 cursor-pointer"
                          title="Delete playlist"
                          aria-label={`Delete ${pl.name}`}
                        >
                          <Trash2 className="h-3.5 w-3.5" />
                        </button>
                      </div>
                    </div>
                  )}
                </div>
              );
            })
          )}
        </div>

        {/* Right Detail Panel */}
        <div className="glass-panel rounded-2xl p-6 space-y-5">
          {activePlaylist ? (
            <>
              <div className="flex flex-wrap items-center justify-between gap-4 border-b border-white/10 pb-4">
                <div>
                  <h2 className="font-display text-xl font-bold text-white">
                    {activePlaylist.name}
                  </h2>
                  <p className="mt-0.5 text-xs text-slate-400">
                    {activePlaylist.description || 'Local collection'} · {activeVideos.length} queued items
                  </p>
                </div>

                <div className="flex flex-wrap items-center gap-2">
                  <button
                    type="button"
                    disabled={activeVideos.length === 0}
                    onClick={() => onBatchDownloadPlaylist(activeVideos, false)}
                    className="inline-flex items-center gap-1.5 rounded-xl border border-white/10 bg-white/[0.07] px-3.5 py-2 text-xs font-semibold text-slate-100 hover:bg-white/15 disabled:opacity-40 cursor-pointer"
                  >
                    <Download className="h-3.5 w-3.5" />
                    <span>Save Video</span>
                  </button>

                  <button
                    type="button"
                    disabled={activeVideos.length === 0}
                    onClick={() => onBatchDownloadPlaylist(activeVideos, true)}
                    className="inline-flex items-center gap-1.5 rounded-xl border border-white/10 bg-white/[0.07] px-3.5 py-2 text-xs font-semibold text-slate-100 hover:bg-white/15 disabled:opacity-40 cursor-pointer"
                  >
                    <Music2 className="h-3.5 w-3.5" />
                    <span>Save Audio</span>
                  </button>

                  {playlistToolsEnabled && (
                    <button
                      type="button"
                      disabled={activeVideos.length === 0}
                      onClick={handleShufflePlay}
                      className="inline-flex items-center gap-1.5 rounded-xl border border-white/10 bg-white/[0.07] px-3.5 py-2 text-xs font-semibold text-slate-100 hover:bg-white/15 disabled:opacity-40 cursor-pointer"
                    >
                      <Shuffle className="h-3.5 w-3.5" />
                      <span>Shuffle</span>
                    </button>
                  )}

                  <button
                    type="button"
                    disabled={activeVideos.length === 0}
                    onClick={() => onPlayPlaylist(activeVideos)}
                    className="inline-flex items-center gap-2 rounded-xl px-4 py-2 text-xs font-semibold text-white transition-opacity hover:opacity-90 disabled:opacity-40 cursor-pointer"
                    style={{ backgroundColor: 'var(--at-accent)' }}
                  >
                    <Play className="h-3.5 w-3.5 fill-current" />
                    <span>Play Queue</span>
                  </button>
                </div>
              </div>

              {playlistToolsEnabled && activePlaylist.videoIds.length > 0 && (
                <div className="flex flex-wrap items-center gap-2.5">
                  <div className="relative flex-1 min-w-[200px]">
                    <Search className="pointer-events-none absolute left-3 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-slate-400" />
                    <input
                      type="text"
                      value={filterText}
                      onChange={(e) => setFilterText(e.target.value)}
                      placeholder="Filter playlist by title or channel…"
                      className="glass-panel w-full rounded-xl py-2 pl-8 pr-3 text-xs text-white placeholder:text-slate-400 focus:border-white/25 focus:outline-none"
                    />
                  </div>
                  <select
                    value={sortBy}
                    onChange={(e) =>
                      setSortBy(e.target.value as 'manual' | 'az' | 'shortest' | 'reverse')
                    }
                    aria-label="Sort playlist"
                    className="glass-panel rounded-xl px-3 py-2 text-xs text-white focus:outline-none cursor-pointer"
                  >
                    <option value="manual" className="bg-slate-900">Sort: Manual Order</option>
                    <option value="reverse" className="bg-slate-900">Sort: Newest Added</option>
                    <option value="az" className="bg-slate-900">Sort: Title (A–Z)</option>
                    <option value="shortest" className="bg-slate-900">Sort: Shortest First</option>
                  </select>
                </div>
              )}

              {activeVideos.length === 0 ? (
                <div className="flex flex-col items-center justify-center py-16 text-center">
                  <ListVideo className="h-8 w-8 text-slate-500" />
                  <p className="mt-3 text-sm font-medium text-slate-300">
                    This playlist is currently empty
                  </p>
                  <p className="mt-1 text-xs text-slate-400">
                    Click the bookmark icon on any video card in Home or Search to save it here.
                  </p>
                </div>
              ) : (
                <div className="divide-y divide-white/5">
                  {activeVideos.map((video, idx) => (
                    <div
                      key={video.id}
                      className="flex flex-col gap-3 py-3.5 sm:flex-row sm:items-center sm:justify-between"
                    >
                      <div className="flex items-center gap-3.5 min-w-0">
                        <span className="w-5 text-right font-mono text-xs tabular-nums text-slate-500 shrink-0">
                          {idx + 1}
                        </span>
                        <button
                          type="button"
                          onClick={() => onPlayVideo(video)}
                          className="relative h-14 w-24 shrink-0 overflow-hidden rounded-lg bg-slate-900 cursor-pointer"
                        >
                          <img
                            src={video.thumbnailUrl}
                            alt={video.title}
                            referrerPolicy="no-referrer"
                            className="h-full w-full object-cover"
                          />
                        </button>
                        <div className="min-w-0">
                          <button
                            type="button"
                            onClick={() => onPlayVideo(video)}
                            className="block text-left font-display text-sm font-semibold text-slate-100 hover:text-white truncate cursor-pointer"
                          >
                            {video.title}
                          </button>
                          <div className="mt-0.5 text-xs text-slate-400">
                            {video.channel} · <span className="font-mono tabular-nums">{video.duration}</span>
                          </div>
                        </div>
                      </div>

                      <div className="flex items-center gap-1.5 shrink-0 pl-8 sm:pl-0">
                        <button
                          type="button"
                          disabled={idx === 0}
                          onClick={() => onReorderVideo(activePlaylist.id, video.id, 'up')}
                          className="rounded-lg bg-white/5 p-1.5 text-slate-300 hover:bg-white/15 disabled:opacity-30 cursor-pointer"
                          title="Move up"
                        >
                          <ArrowUp className="h-3.5 w-3.5" />
                        </button>
                        <button
                          type="button"
                          disabled={idx === activeVideos.length - 1}
                          onClick={() => onReorderVideo(activePlaylist.id, video.id, 'down')}
                          className="rounded-lg bg-white/5 p-1.5 text-slate-300 hover:bg-white/15 disabled:opacity-30 cursor-pointer"
                          title="Move down"
                        >
                          <ArrowDown className="h-3.5 w-3.5" />
                        </button>
                        <button
                          type="button"
                          onClick={() => onRemoveVideo(activePlaylist.id, video.id)}
                          className="rounded-lg bg-white/5 p-1.5 text-slate-400 hover:bg-rose-500/20 hover:text-rose-300 cursor-pointer"
                          title="Remove from playlist"
                        >
                          <Trash2 className="h-3.5 w-3.5" />
                        </button>
                      </div>
                    </div>
                  ))}
                </div>
              )}
            </>
          ) : (
            <div className="py-16 text-center text-sm text-slate-400">
              Select or create a playlist to begin.
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
