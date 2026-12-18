import { useState } from 'react';
import {
  CheckCircle2,
  Download,
  HardDrive,
  Pause,
  Play,
  RotateCcw,
  Trash2,
} from 'lucide-react';
import type { DownloadTask, VideoItem } from '../types';

interface DownloadsViewProps {
  downloads: DownloadTask[];
  downloadDir: string;
  smartNamingEnabled: boolean;
  defaultQuality: string;
  filenameTemplate: string;
  downloadLimitsEnabled: boolean;
  maxConcurrent: number;
  bandwidthCapMbps: number;
  onTogglePause: (id: string) => void;
  onRetry: (id: string) => void;
  onRemove: (id: string) => void;
  onPlayOffline: (video: VideoItem) => void;
}

export function DownloadsView({
  downloads,
  downloadDir,
  smartNamingEnabled,
  defaultQuality,
  filenameTemplate,
  downloadLimitsEnabled,
  maxConcurrent,
  bandwidthCapMbps,
  onTogglePause,
  onRetry,
  onRemove,
  onPlayOffline,
}: DownloadsViewProps) {
  const [filter, setFilter] = useState<'all' | 'active' | 'completed'>('all');

  const filtered = downloads.filter((d) => {
    if (filter === 'active') {
      return d.status === 'downloading' || d.status === 'paused' || d.status === 'queued' || d.status === 'failed';
    }
    if (filter === 'completed') return d.status === 'completed';
    return true;
  });

  const completedCount = downloads.filter((d) => d.status === 'completed').length;
  const totalStoredMb = downloads
    .filter((d) => d.status === 'completed')
    .reduce((acc, d) => acc + d.totalMb, 0);

  return (
    <div className="space-y-8 pb-8">
      <div className="flex flex-col gap-4 md:flex-row md:items-end md:justify-between">
        <div>
          <h1 className="font-display text-2xl font-bold tracking-tight text-white">
            Download Manager &amp; Offline Library
          </h1>
          <p className="mt-1 font-mono text-[11px] text-slate-400">
            Save location: {downloadDir}
            {smartNamingEnabled ? ` · Default: ${defaultQuality} · ${filenameTemplate}` : ''}
            {downloadLimitsEnabled
              ? ` · Max ${maxConcurrent} active${bandwidthCapMbps > 0 ? ` · Cap ${bandwidthCapMbps} MB/s` : ''}`
              : ''}
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-4">
          <div className="flex items-center gap-2 text-xs text-slate-300 font-mono tabular-nums">
            <HardDrive className="h-4 w-4 text-slate-400" />
            <span>
              {completedCount} files · {(totalStoredMb / 1024).toFixed(2)} GB stored
            </span>
          </div>

          <div className="glass-panel flex items-center rounded-xl p-1 text-xs">
            {(
              [
                ['all', 'All'],
                ['active', 'Active'],
                ['completed', 'Offline Ready'],
              ] as const
            ).map(([key, label]) => (
              <button
                key={key}
                type="button"
                onClick={() => setFilter(key)}
                className={`rounded-lg px-3 py-1.5 font-medium transition-colors cursor-pointer ${
                  filter === key ? 'bg-white/15 text-white' : 'text-slate-400 hover:text-white'
                }`}
              >
                {label}
              </button>
            ))}
          </div>
        </div>
      </div>

      {filtered.length === 0 ? (
        <div className="glass-panel flex flex-col items-center justify-center rounded-2xl px-6 py-16 text-center">
          <Download className="h-8 w-8 text-slate-500" />
          <h2 className="mt-3 font-display text-lg font-semibold text-white">
            No downloads queued yet
          </h2>
          <p className="mt-1 max-w-md text-sm text-slate-400">
            Click or hold Download on any video card to save it for offline viewing.
          </p>
        </div>
      ) : (
        <div className="space-y-3">
          {filtered.map((task) => {
            const isDone = task.status === 'completed';
            const isPaused = task.status === 'paused';
            const isFailed = task.status === 'failed';
            return (
              <div key={task.id} className="glass-panel rounded-2xl p-4 sm:p-5 space-y-3.5">
                <div className="flex flex-col gap-4 sm:flex-row sm:items-center sm:justify-between">
                  <div className="flex items-center gap-4 min-w-0">
                    <img
                      src={task.video.thumbnailUrl}
                      alt={task.video.title}
                      referrerPolicy="no-referrer"
                      className="h-16 w-28 shrink-0 rounded-xl object-cover bg-slate-900"
                    />
                    <div className="min-w-0 space-y-1">
                      <h3 className="font-display text-sm font-semibold text-white truncate">
                        {task.video.title}
                      </h3>
                      <div className="flex flex-wrap items-center gap-2 text-xs text-slate-400">
                        <span>{task.video.channel}</span>
                        <span aria-hidden="true">·</span>
                        <span className="font-mono text-slate-300">
                          {task.quality} {task.format}
                        </span>
                        <span aria-hidden="true">·</span>
                        <span className="font-mono tabular-nums">
                          {task.downloadedMb.toFixed(1)} / {task.totalMb.toFixed(1)} MB
                        </span>
                        {!isDone && !isPaused && !isFailed && (
                          <>
                            <span aria-hidden="true">·</span>
                            <span className="font-mono tabular-nums text-emerald-400">
                              {task.speedMbps.toFixed(1)} MB/s
                            </span>
                          </>
                        )}
                      </div>
                      <p className="font-mono text-[11px] text-slate-500 truncate">
                        {task.savedPath}
                      </p>
                    </div>
                  </div>

                  <div className="flex items-center gap-2 shrink-0">
                    {isDone ? (
                      <button
                        type="button"
                        onClick={() => onPlayOffline(task.video)}
                        className="inline-flex items-center gap-1.5 rounded-xl px-4 py-2 text-xs font-semibold text-white cursor-pointer"
                        style={{ backgroundColor: 'var(--at-accent)' }}
                      >
                        <Play className="h-3.5 w-3.5 fill-current" />
                        <span>Play Offline</span>
                      </button>
                    ) : isFailed ? (
                      <button
                        type="button"
                        onClick={() => onRetry(task.id)}
                        className="inline-flex items-center gap-1.5 rounded-xl border px-3.5 py-2 text-xs font-bold text-white cursor-pointer"
                        style={{ backgroundColor: 'var(--at-accent-soft)', borderColor: 'var(--at-accent)' }}
                      >
                        <RotateCcw className="h-3.5 w-3.5" />
                        <span>Retry</span>
                      </button>
                    ) : (
                      <button
                        type="button"
                        onClick={() => onTogglePause(task.id)}
                        className="glass-panel inline-flex items-center gap-1.5 rounded-xl px-3.5 py-2 text-xs font-semibold text-slate-100 hover:bg-white/15 cursor-pointer"
                      >
                        {isPaused ? (
                          <>
                            <Play className="h-3.5 w-3.5" />
                            <span>Resume</span>
                          </>
                        ) : (
                          <>
                            <Pause className="h-3.5 w-3.5" />
                            <span>Pause</span>
                          </>
                        )}
                      </button>
                    )}

                    <button
                      type="button"
                      onClick={() => onRemove(task.id)}
                      className="rounded-xl bg-white/5 p-2 text-slate-400 hover:bg-rose-500/20 hover:text-rose-300 cursor-pointer"
                      title="Remove from downloads"
                      aria-label={`Remove ${task.video.title}`}
                    >
                      <Trash2 className="h-4 w-4" />
                    </button>
                  </div>
                </div>

                {/* Progress Bar & Status Label */}
                <div className="space-y-1.5">
                  <div className="flex items-center justify-between text-[11px]">
                    <span className="inline-flex items-center gap-1.5 font-medium text-slate-300">
                      {isDone && <CheckCircle2 className="h-3.5 w-3.5 text-emerald-400" />}
                      {isDone
                        ? 'Completed — Ready for offline playback'
                        : isFailed
                          ? 'Download interrupted — click Retry'
                          : isPaused
                            ? 'Paused — Byte range checkpoint saved'
                            : task.status === 'queued'
                              ? 'Queued — Waiting for open download slot'
                              : 'Downloading adaptive InnerTube chunks...'}
                    </span>
                    <span className="font-mono tabular-nums text-slate-300">
                      {Math.round(task.progress)}%
                    </span>
                  </div>
                  <div className="h-1.5 w-full overflow-hidden rounded-full bg-white/10">
                    <div
                      className="h-full rounded-full transition-[width] duration-200"
                      style={{
                        width: `${task.progress}%`,
                        backgroundColor: isDone
                          ? '#10b981'
                          : isFailed
                            ? '#ef4444'
                            : 'var(--at-accent)',
                      }}
                    />
                  </div>
                </div>
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}
