import { useRef, useState } from 'react';
import { motion } from 'motion/react';
import { GripHorizontal, Maximize2, Pause, Play, X } from 'lucide-react';
import type { VideoItem } from '../types';

interface FloatingPipWindowProps {
  video: VideoItem;
  isPlaying: boolean;
  currentTime: number;
  offlineMode: boolean;
  onTogglePlay: () => void;
  onExpand: () => void;
  onClose: () => void;
}

export function FloatingPipWindow({
  video,
  isPlaying,
  currentTime,
  offlineMode,
  onTogglePlay,
  onExpand,
  onClose,
}: FloatingPipWindowProps) {
  const iframeRef = useRef<HTMLIFrameElement>(null);
  const [pipPlaying, setPipPlaying] = useState(isPlaying);
  const duration = Math.max(60, video.durationSeconds || 600);
  const pct = Math.min(100, (currentTime / duration) * 100);

  const togglePipPlay = () => {
    if (offlineMode) {
      onTogglePlay();
      return;
    }
    const next = !pipPlaying;
    setPipPlaying(next);
    iframeRef.current?.contentWindow?.postMessage(
      JSON.stringify({ event: 'command', func: next ? 'playVideo' : 'pauseVideo', args: [] }),
      '*'
    );
  };

  return (
    <motion.div
      drag
      dragMomentum={false}
      initial={{ opacity: 0, scale: 0.92, y: 24 }}
      animate={{ opacity: 1, scale: 1, y: 0 }}
      exit={{ opacity: 0, scale: 0.92, y: 24 }}
      transition={{ duration: 0.18 }}
      className="fixed bottom-24 right-6 z-50 w-[340px] sm:w-[380px] overflow-hidden rounded-2xl border border-white/20 bg-[#0b0e16]/95 shadow-2xl backdrop-blur-xl"
    >
      {/* Drag Handle Header */}
      <div className="flex items-center justify-between border-b border-white/10 px-3 py-2 cursor-grab active:cursor-grabbing">
        <div className="flex items-center gap-2 min-w-0">
          <GripHorizontal className="h-4 w-4 text-slate-400 shrink-0" />
          <span className="truncate text-xs font-semibold text-slate-200">{video.title}</span>
        </div>
        <div className="flex items-center gap-1 shrink-0 pl-2">
          <button
            type="button"
            onClick={onExpand}
            className="rounded-md p-1 text-slate-300 hover:bg-white/10 hover:text-white cursor-pointer"
            title="Restore Cinema Player"
            aria-label="Expand Picture-in-Picture"
          >
            <Maximize2 className="h-3.5 w-3.5" />
          </button>
          <button
            type="button"
            onClick={onClose}
            className="rounded-md p-1 text-slate-300 hover:bg-white/10 hover:text-white cursor-pointer"
            title="Close PiP"
            aria-label="Close Picture-in-Picture"
          >
            <X className="h-3.5 w-3.5" />
          </button>
        </div>
      </div>

      {/* Video Preview Frame (Zero External Browser Links) */}
      <div className="group relative aspect-video w-full bg-black select-none">
        {!offlineMode ? (
          <>
            <iframe
              ref={iframeRef}
              src={`https://www.youtube-nocookie.com/embed/${video.id}?autoplay=${
                isPlaying ? 1 : 0
              }&controls=0&rel=0&modestbranding=1&iv_load_policy=3&fs=0&disablekb=1&playsinline=1&enablejsapi=1`}
              title={`PiP: ${video.title}`}
              allow="accelerometer; autoplay; clipboard-write; encrypted-media; gyroscope; picture-in-picture"
              className="pointer-events-none h-full w-full border-0"
            />
            <button
              type="button"
              onClick={togglePipPlay}
              aria-label={pipPlaying ? 'Pause PiP' : 'Play PiP'}
              className={`absolute inset-0 flex items-center justify-center transition-opacity cursor-pointer ${
                pipPlaying ? 'bg-transparent opacity-0 group-hover:opacity-100' : 'bg-black/45 opacity-100'
              }`}
            >
              <span
                className="flex h-10 w-10 items-center justify-center rounded-full text-white shadow-lg"
                style={{ backgroundColor: 'var(--at-accent)' }}
              >
                {pipPlaying ? (
                  <Pause className="h-4 w-4 fill-current" />
                ) : (
                  <Play className="h-4 w-4 fill-current ml-0.5" />
                )}
              </span>
            </button>
          </>
        ) : (
          <>
            <img
              src={video.thumbnailUrl}
              alt={video.title}
              referrerPolicy="no-referrer"
              className="h-full w-full object-cover opacity-90"
            />
            <div className="absolute inset-0 bg-gradient-to-t from-black/80 via-transparent to-transparent" />
            <div className="absolute bottom-3 left-3 right-3 flex items-center justify-between">
              <button
                type="button"
                onClick={onTogglePlay}
                className="flex h-8 w-8 items-center justify-center rounded-full text-white cursor-pointer"
                style={{ backgroundColor: 'var(--at-accent)' }}
                aria-label={isPlaying ? 'Pause PiP' : 'Play PiP'}
              >
                {isPlaying ? (
                  <Pause className="h-4 w-4 fill-current" />
                ) : (
                  <Play className="h-4 w-4 fill-current ml-0.5" />
                )}
              </button>
              <span className="font-mono text-[11px] text-slate-200">Offline PiP</span>
            </div>
          </>
        )}
      </div>

      {/* Subtle Progress Hairline */}
      <div className="h-1 w-full bg-white/10">
        <div
          className="h-full transition-[width] duration-200"
          style={{ width: `${pct}%`, backgroundColor: 'var(--at-accent)' }}
        />
      </div>
    </motion.div>
  );
}
