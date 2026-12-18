import { useCallback, useEffect, useRef, useState } from 'react';
import { motion } from 'motion/react';
import { GripHorizontal, Maximize2, Pause, Play, SkipBack, SkipForward, X } from 'lucide-react';
import type { VideoItem } from '../types';

interface FloatingPipWindowProps {
  video: VideoItem;
  isPlaying: boolean;
  isMuted?: boolean;
  playbackRate?: number;
  volume?: number;
  currentTime: number;
  offlineMode: boolean;
  onTogglePlay: () => void;
  onPrevTrack: () => void;
  onNextTrack: () => void;
  onExpand: () => void;
  onClose: () => void;
}

type PipSizeKey = 'S' | 'M' | 'L';

const PIP_SIZES: Record<PipSizeKey, { width: number; height: number; next: PipSizeKey }> = {
  S: { width: 320, height: 180, next: 'M' },
  M: { width: 420, height: 236, next: 'L' },
  L: { width: 560, height: 315, next: 'S' },
};

export function FloatingPipWindow({
  video,
  isPlaying,
  isMuted = false,
  playbackRate = 1,
  volume = 1,
  currentTime,
  offlineMode,
  onTogglePlay,
  onPrevTrack,
  onNextTrack,
  onExpand,
  onClose,
}: FloatingPipWindowProps) {
  const iframeRef = useRef<HTMLIFrameElement>(null);
  const [pipPlaying, setPipPlaying] = useState(isPlaying);
  const [sizeKey, setSizeKey] = useState<PipSizeKey>('M');
  const [isDragging, setIsDragging] = useState(false);
  const [embedStartSec, setEmbedStartSec] = useState(() => Math.floor(currentTime));
  const lastVideoIdRef = useRef(video.id);

  useEffect(() => {
    if (lastVideoIdRef.current !== video.id) {
      lastVideoIdRef.current = video.id;
      setEmbedStartSec(Math.floor(currentTime));
    }
  }, [video.id, currentTime]);

  const postPipCmd = useCallback((func: string, args: unknown[] = []) => {
    iframeRef.current?.contentWindow?.postMessage(
      JSON.stringify({ event: 'command', func, args }),
      '*'
    );
  }, []);

  const dims = PIP_SIZES[sizeKey];
  const margin = 20;

  const [pos, setPos] = useState<{ x: number; y: number }>(() => {
    if (typeof window === 'undefined') return { x: 40, y: 40 };
    return {
      x: Math.max(margin, window.innerWidth - PIP_SIZES.M.width - margin),
      y: Math.max(margin, window.innerHeight - PIP_SIZES.M.height - 96),
    };
  });

  const dragStartRef = useRef<{
    pointerX: number;
    pointerY: number;
    startX: number;
    startY: number;
    moved: boolean;
  } | null>(null);

  const clampPos = useCallback(
    (x: number, y: number, w: number, h: number) => {
      const maxX = Math.max(margin, window.innerWidth - w - margin);
      const maxY = Math.max(margin, window.innerHeight - h - margin);
      return {
        x: Math.min(maxX, Math.max(margin, x)),
        y: Math.min(maxY, Math.max(margin, y)),
      };
    },
    []
  );

  // Snap to nearest screen corner on drag release (matching native Win32 snap_pip_to_corner)
  const snapToCorner = useCallback(
    (x: number, y: number, w: number, h: number) => {
      const maxX = Math.max(margin, window.innerWidth - w - margin);
      const maxY = Math.max(margin, window.innerHeight - h - margin);
      const cx = x + w / 2;
      const cy = y + h / 2;
      const snappedX = cx < window.innerWidth / 2 ? margin : maxX;
      const snappedY = cy < window.innerHeight / 2 ? margin : maxY;
      return { x: snappedX, y: snappedY };
    },
    []
  );

  useEffect(() => {
    setPipPlaying(isPlaying);
    if (!offlineMode) {
      postPipCmd(isPlaying ? 'playVideo' : 'pauseVideo');
    }
  }, [isPlaying, video.id, offlineMode, postPipCmd]);

  useEffect(() => {
    if (!offlineMode) postPipCmd(isMuted ? 'mute' : 'unMute');
  }, [isMuted, offlineMode, postPipCmd]);

  useEffect(() => {
    if (!offlineMode) postPipCmd('setVolume', [Math.round(Math.min(1, Math.max(0, volume)) * 100)]);
  }, [volume, offlineMode, postPipCmd]);

  useEffect(() => {
    if (!offlineMode) postPipCmd('setPlaybackRate', [playbackRate]);
  }, [playbackRate, offlineMode, postPipCmd]);

  useEffect(() => {
    setPos((prev) => clampPos(prev.x, prev.y, dims.width, dims.height));
  }, [dims.width, dims.height, clampPos]);

  useEffect(() => {
    const onResize = () => {
      setPos((prev) => clampPos(prev.x, prev.y, dims.width, dims.height));
    };
    window.addEventListener('resize', onResize);
    return () => window.removeEventListener('resize', onResize);
  }, [dims.width, dims.height, clampPos]);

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
    onTogglePlay();
  };

  return (
    <motion.div
      initial={{ opacity: 0, scale: 0.9 }}
      animate={{ opacity: 1, scale: 1 }}
      exit={{ opacity: 0, scale: 0.9 }}
      transition={{ duration: 0.16 }}
      style={{
        left: pos.x,
        top: pos.y,
        width: `min(${dims.width}px, calc(100vw - 24px))`,
        height: dims.height,
        borderColor: isDragging ? 'var(--at-accent)' : 'rgba(255,255,255,0.22)',
      }}
      onPointerDown={(e) => {
        if ((e.target as HTMLElement).closest('button')) return;
        if (e.button !== 0) return;
        e.currentTarget.setPointerCapture(e.pointerId);
        setIsDragging(true);
        dragStartRef.current = {
          pointerX: e.clientX,
          pointerY: e.clientY,
          startX: pos.x,
          startY: pos.y,
          moved: false,
        };
      }}
      onPointerMove={(e) => {
        const d = dragStartRef.current;
        if (!d) return;
        const dx = e.clientX - d.pointerX;
        const dy = e.clientY - d.pointerY;
        if (Math.hypot(dx, dy) > 4) d.moved = true;
        if (d.moved) {
          setPos(clampPos(d.startX + dx, d.startY + dy, dims.width, dims.height));
        }
      }}
      onPointerUp={(e) => {
        const d = dragStartRef.current;
        if (!d) return;
        if (e.currentTarget.hasPointerCapture(e.pointerId)) {
          e.currentTarget.releasePointerCapture(e.pointerId);
        }
        dragStartRef.current = null;
        setIsDragging(false);
        if (d.moved) {
          setPos((curr) => snapToCorner(curr.x, curr.y, dims.width, dims.height));
        } else {
          togglePipPlay();
        }
      }}
      onPointerCancel={() => {
        dragStartRef.current = null;
        setIsDragging(false);
      }}
      className={`group fixed z-50 overflow-hidden rounded-2xl border bg-[#090b10] shadow-[0_24px_56px_rgba(0,0,0,0.75)] select-none cursor-move touch-none ${
        isDragging ? '' : 'transition-[left,top,width,height] duration-200 ease-out'
      }`}
    >
      {/* Video Frame */}
      <div className="relative h-full w-full bg-black">
        {!offlineMode ? (
          <iframe
            ref={iframeRef}
            key={video.id}
            src={`https://www.youtube-nocookie.com/embed/${video.id}?autoplay=${
              isPlaying ? 1 : 0
            }&controls=0&rel=0&modestbranding=1&iv_load_policy=3&fs=0&disablekb=1&playsinline=1&enablejsapi=1&mute=${
              isMuted ? 1 : 0
            }${embedStartSec > 0 ? `&start=${embedStartSec}` : ''}`}
            title={`PiP: ${video.title}`}
            allow="accelerometer; autoplay; clipboard-write; encrypted-media; gyroscope; picture-in-picture"
            onLoad={() => {
              postPipCmd('setVolume', [Math.round(Math.min(1, Math.max(0, volume)) * 100)]);
              postPipCmd('setPlaybackRate', [playbackRate]);
              postPipCmd(isMuted ? 'mute' : 'unMute');
            }}
            className="pointer-events-none h-full w-full border-0"
          />
        ) : (
          <img
            src={video.thumbnailUrl}
            alt={video.title}
            referrerPolicy="no-referrer"
            className="h-full w-full object-cover opacity-90"
          />
        )}

        {/* Hover / Paused Overlay Controls matching native pip_window.slint */}
        <div
          className={`absolute inset-0 flex flex-col justify-between p-3 bg-gradient-to-b from-black/80 via-transparent to-black/85 transition-opacity duration-150 ${
            !pipPlaying || isDragging ? 'opacity-100' : 'opacity-0 group-hover:opacity-100'
          }`}
        >
          {/* Top Bar: Drag Grip + Title + Size Preset (S/M/L) + Close */}
          <div className="flex items-center justify-between gap-2">
            <div className="flex items-center gap-1.5 min-w-0">
              <GripHorizontal className="h-3.5 w-3.5 text-white/70 shrink-0" />
              <span className="truncate text-xs font-semibold text-white">{video.title}</span>
            </div>

            <div className="flex items-center gap-1.5 shrink-0">
              <button
                type="button"
                onClick={(e) => {
                  e.stopPropagation();
                  setSizeKey(PIP_SIZES[sizeKey].next);
                }}
                className="flex h-7 w-7 items-center justify-center rounded-full border border-white/20 bg-black/60 text-[11px] font-bold text-white hover:bg-white/25 cursor-pointer"
                title={`PiP Size: ${sizeKey} (click to cycle S / M / L)`}
              >
                {sizeKey}
              </button>
              <button
                type="button"
                onClick={(e) => {
                  e.stopPropagation();
                  onClose();
                }}
                className="flex h-7 w-7 items-center justify-center rounded-full bg-black/60 text-white hover:bg-rose-500/85 cursor-pointer"
                title="Close PiP"
                aria-label="Close Picture-in-Picture"
              >
                <X className="h-3.5 w-3.5" />
              </button>
            </div>
          </div>

          {/* Bottom Action Cluster: Prev / Play-Pause / Next / Expand */}
          <div className="flex items-center justify-center gap-2 pb-1">
            <button
              type="button"
              onClick={(e) => {
                e.stopPropagation();
                onPrevTrack();
              }}
              className="flex h-8 w-8 items-center justify-center rounded-lg border border-white/15 bg-black/65 text-white hover:bg-white/25 cursor-pointer"
              title="Previous track"
              aria-label="Previous track"
            >
              <SkipBack className="h-3.5 w-3.5 fill-current" />
            </button>

            <button
              type="button"
              onClick={(e) => {
                e.stopPropagation();
                togglePipPlay();
              }}
              className="inline-flex h-8 items-center gap-1.5 rounded-lg px-3.5 text-xs font-bold text-white shadow cursor-pointer"
              style={{ backgroundColor: 'var(--at-accent)' }}
            >
              {pipPlaying ? (
                <>
                  <Pause className="h-3.5 w-3.5 fill-current" />
                  <span>Pause</span>
                </>
              ) : (
                <>
                  <Play className="h-3.5 w-3.5 fill-current" />
                  <span>Play</span>
                </>
              )}
            </button>

            <button
              type="button"
              onClick={(e) => {
                e.stopPropagation();
                onNextTrack();
              }}
              className="flex h-8 w-8 items-center justify-center rounded-lg border border-white/15 bg-black/65 text-white hover:bg-white/25 cursor-pointer"
              title="Next track"
              aria-label="Next track"
            >
              <SkipForward className="h-3.5 w-3.5 fill-current" />
            </button>

            <button
              type="button"
              onClick={(e) => {
                e.stopPropagation();
                onExpand();
              }}
              className="inline-flex h-8 items-center gap-1.5 rounded-lg border border-white/20 bg-white/15 px-3 text-xs font-semibold text-white hover:bg-white/25 cursor-pointer"
              title="Expand to Cinema Player"
            >
              <Maximize2 className="h-3.5 w-3.5" />
              <span>Expand</span>
            </button>
          </div>
        </div>

        {/* Always-Visible 3px Bottom Playback Progress Bar */}
        <div className="pointer-events-none absolute inset-x-0 bottom-0 h-[3px] bg-white/15">
          <div
            className="h-full transition-[width] duration-200"
            style={{ width: `${pct}%`, backgroundColor: 'var(--at-accent)' }}
          />
        </div>
      </div>
    </motion.div>
  );
}
