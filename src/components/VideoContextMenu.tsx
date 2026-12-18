import { useEffect, useRef } from 'react';
import {
  Bookmark,
  Clock,
  Copy,
  Download,
  EyeOff,
  ListPlus,
  PictureInPicture2,
  Play,
  Tv,
} from 'lucide-react';
import type { VideoItem } from '../types';

interface VideoContextMenuProps {
  video: VideoItem;
  x: number;
  y: number;
  watchLaterEnabled: boolean;
  isInWatchLater: boolean;
  channelFilterEnabled: boolean;
  defaultQuality: string;
  onClose: () => void;
  onPlay: (video: VideoItem) => void;
  onPlayInPip: (video: VideoItem) => void;
  onAddToQueue: (video: VideoItem) => void;
  onToggleWatchLater: (video: VideoItem) => void;
  onAddToPlaylist: (video: VideoItem) => void;
  onOpenChannel: (channelName: string) => void;
  onMuteChannel: (channelName: string) => void;
  onCopyLink: (video: VideoItem) => void;
  onDownload: (video: VideoItem, quality: string) => void;
}

export function VideoContextMenu({
  video,
  x,
  y,
  watchLaterEnabled,
  isInWatchLater,
  channelFilterEnabled,
  defaultQuality,
  onClose,
  onPlay,
  onPlayInPip,
  onAddToQueue,
  onToggleWatchLater,
  onAddToPlaylist,
  onOpenChannel,
  onMuteChannel,
  onCopyLink,
  onDownload,
}: VideoContextMenuProps) {
  const menuRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const onPointerDown = (e: MouseEvent) => {
      if (menuRef.current && !menuRef.current.contains(e.target as Node)) {
        onClose();
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose();
    };
    const onScroll = () => onClose();

    window.addEventListener('mousedown', onPointerDown);
    window.addEventListener('keydown', onKeyDown);
    window.addEventListener('scroll', onScroll, true);
    return () => {
      window.removeEventListener('mousedown', onPointerDown);
      window.removeEventListener('keydown', onKeyDown);
      window.removeEventListener('scroll', onScroll, true);
    };
  }, [onClose]);

  const menuWidth = 232;
  const estHeight = 340;
  const clampedX = Math.min(Math.max(12, x), Math.max(12, window.innerWidth - menuWidth - 12));
  const clampedY = Math.min(Math.max(12, y), Math.max(12, window.innerHeight - estHeight - 12));

  const run = (fn: () => void) => {
    fn();
    onClose();
  };

  return (
    <div
      ref={menuRef}
      role="menu"
      style={{ left: clampedX, top: clampedY, width: menuWidth }}
      onContextMenu={(e) => e.preventDefault()}
      className="fixed z-50 overflow-hidden rounded-2xl border border-white/15 bg-[#0c111cf2] p-1.5 shadow-[0_24px_56px_rgba(0,0,0,0.75)] backdrop-blur-xl"
    >
      <div className="border-b border-white/10 px-2.5 py-2">
        <p className="truncate text-xs font-bold text-white">{video.title}</p>
        {video.channel && <p className="truncate text-[10px] text-slate-400">{video.channel}</p>}
      </div>

      <div className="py-1 space-y-0.5 text-xs">
        <button
          type="button"
          role="menuitem"
          onClick={() => run(() => onPlay(video))}
          className="flex w-full items-center gap-2.5 rounded-lg px-2.5 py-2 text-left font-medium text-slate-100 hover:bg-white/10 cursor-pointer"
        >
          <Play className="h-3.5 w-3.5" style={{ color: 'var(--at-accent-text)' }} />
          <span>Play Now</span>
        </button>

        <button
          type="button"
          role="menuitem"
          onClick={() => run(() => onPlayInPip(video))}
          className="flex w-full items-center gap-2.5 rounded-lg px-2.5 py-2 text-left font-medium text-slate-100 hover:bg-white/10 cursor-pointer"
        >
          <PictureInPicture2 className="h-3.5 w-3.5 text-slate-300" />
          <span>Play in PiP</span>
        </button>

        <button
          type="button"
          role="menuitem"
          onClick={() => run(() => onAddToQueue(video))}
          className="flex w-full items-center gap-2.5 rounded-lg px-2.5 py-2 text-left font-medium text-slate-100 hover:bg-white/10 cursor-pointer"
        >
          <ListPlus className="h-3.5 w-3.5 text-slate-300" />
          <span>Add to Queue</span>
        </button>

        {watchLaterEnabled && (
          <button
            type="button"
            role="menuitem"
            onClick={() => run(() => onToggleWatchLater(video))}
            className="flex w-full items-center gap-2.5 rounded-lg px-2.5 py-2 text-left font-medium text-slate-100 hover:bg-white/10 cursor-pointer"
          >
            <Clock
              className="h-3.5 w-3.5"
              style={isInWatchLater ? { color: 'var(--at-accent-text)' } : undefined}
            />
            <span>{isInWatchLater ? 'Remove from Watch Later' : 'Save to Watch Later'}</span>
          </button>
        )}

        <button
          type="button"
          role="menuitem"
          onClick={() => run(() => onAddToPlaylist(video))}
          className="flex w-full items-center gap-2.5 rounded-lg px-2.5 py-2 text-left font-medium text-slate-100 hover:bg-white/10 cursor-pointer"
        >
          <Bookmark className="h-3.5 w-3.5 text-slate-300" />
          <span>Save to Playlist…</span>
        </button>

        <button
          type="button"
          role="menuitem"
          onClick={() => run(() => onDownload(video, defaultQuality))}
          className="flex w-full items-center gap-2.5 rounded-lg px-2.5 py-2 text-left font-medium text-slate-100 hover:bg-white/10 cursor-pointer"
        >
          <Download className="h-3.5 w-3.5 text-slate-300" />
          <span>Download ({defaultQuality})</span>
        </button>

        <div className="my-1 border-t border-white/10" />

        {video.channel && (
          <button
            type="button"
            role="menuitem"
            onClick={() => run(() => onOpenChannel(video.channel))}
            className="flex w-full items-center gap-2.5 rounded-lg px-2.5 py-2 text-left font-medium text-slate-100 hover:bg-white/10 cursor-pointer"
          >
            <Tv className="h-3.5 w-3.5 text-slate-300" />
            <span>Open Channel</span>
          </button>
        )}

        <button
          type="button"
          role="menuitem"
          onClick={() => run(() => onCopyLink(video))}
          className="flex w-full items-center gap-2.5 rounded-lg px-2.5 py-2 text-left font-medium text-slate-100 hover:bg-white/10 cursor-pointer"
        >
          <Copy className="h-3.5 w-3.5 text-slate-300" />
          <span>Copy Video Link</span>
        </button>

        {channelFilterEnabled && video.channel && (
          <button
            type="button"
            role="menuitem"
            onClick={() => run(() => onMuteChannel(video.channel))}
            className="flex w-full items-center gap-2.5 rounded-lg px-2.5 py-2 text-left font-medium text-rose-300 hover:bg-rose-500/20 cursor-pointer"
          >
            <EyeOff className="h-3.5 w-3.5" />
            <span>Mute Channel</span>
          </button>
        )}
      </div>
    </div>
  );
}
