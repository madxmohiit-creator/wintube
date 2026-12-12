import { useState } from 'react';
import { Check, FolderPlus, X } from 'lucide-react';
import type { Playlist, VideoItem } from '../types';

interface PlaylistPickerModalProps {
  video: VideoItem;
  playlists: Playlist[];
  onToggleInPlaylist: (playlistId: string, videoId: string) => void;
  onCreateAndAdd: (name: string, videoId: string) => void;
  onClose: () => void;
}

export function PlaylistPickerModal({
  video,
  playlists,
  onToggleInPlaylist,
  onCreateAndAdd,
  onClose,
}: PlaylistPickerModalProps) {
  const [newName, setNewName] = useState('');

  const handleCreate = (e: React.FormEvent) => {
    e.preventDefault();
    if (!newName.trim()) return;
    onCreateAndAdd(newName.trim(), video.id);
    setNewName('');
  };

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/70 p-4 backdrop-blur-sm"
      onClick={onClose}
    >
      <div
        className="glass-panel w-full max-w-md rounded-3xl p-6 shadow-2xl space-y-5"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-start justify-between gap-3 border-b border-white/10 pb-4">
          <div className="min-w-0">
            <h2 className="font-display text-lg font-bold text-white">Save to Playlist</h2>
            <p className="mt-0.5 truncate text-xs text-slate-400">{video.title}</p>
          </div>
          <button
            type="button"
            onClick={onClose}
            className="rounded-lg p-1.5 text-slate-400 hover:bg-white/10 hover:text-white cursor-pointer"
            aria-label="Close playlist picker"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <div className="space-y-2 max-h-56 overflow-y-auto rail-scroll">
          {playlists.map((pl) => {
            const included = pl.videoIds.includes(video.id);
            return (
              <button
                key={pl.id}
                type="button"
                onClick={() => onToggleInPlaylist(pl.id, video.id)}
                className="flex w-full items-center justify-between rounded-xl border border-white/10 bg-white/[0.03] px-4 py-3 text-left text-xs hover:bg-white/[0.08] transition-colors cursor-pointer"
              >
                <div>
                  <div className="font-semibold text-white">{pl.name}</div>
                  <div className="text-slate-400 tabular-nums">{pl.videoIds.length} videos</div>
                </div>
                <span
                  className={`flex h-5 w-5 items-center justify-center rounded-md border ${
                    included ? 'border-transparent text-white' : 'border-white/25'
                  }`}
                  style={included ? { backgroundColor: 'var(--at-accent)' } : undefined}
                >
                  {included && <Check className="h-3.5 w-3.5" />}
                </span>
              </button>
            );
          })}
        </div>

        <form onSubmit={handleCreate} className="flex items-center gap-2 pt-2 border-t border-white/10">
          <input
            type="text"
            value={newName}
            onChange={(e) => setNewName(e.target.value)}
            placeholder="Or create new playlist..."
            className="flex-1 rounded-xl border border-white/10 bg-black/30 px-3.5 py-2 text-xs text-white placeholder:text-slate-500 focus:border-white/25 focus:outline-none"
          />
          <button
            type="submit"
            className="inline-flex items-center gap-1.5 rounded-xl px-3.5 py-2 text-xs font-semibold text-white cursor-pointer"
            style={{ backgroundColor: 'var(--at-accent)' }}
          >
            <FolderPlus className="h-3.5 w-3.5" />
            <span>Add</span>
          </button>
        </form>
      </div>
    </div>
  );
}
