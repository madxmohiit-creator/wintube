import { useCallback, useEffect, useRef, useState } from 'react';
import {
  ArrowLeft,
  Download,
  Languages,
  Maximize,
  Maximize2,
  MessageSquare,
  Pause,
  PictureInPicture2,
  Play,
  Plus,
  RotateCcw,
  RotateCw,
  ThumbsDown,
  ThumbsUp,
  Volume2,
  VolumeX,
} from 'lucide-react';
import type {
  CaptionTrackOption,
  StreamFormat,
  VideoComment,
  VideoEngagement,
  VideoItem,
} from '../types';

const FALLBACK_PLAYER_LANGUAGES: CaptionTrackOption[] = [
  { code: 'en', label: 'English', isAuto: false },
  { code: 'hi', label: 'Hindi', isAuto: false },
  { code: 'es', label: 'Spanish', isAuto: false },
  { code: 'fr', label: 'French', isAuto: false },
  { code: 'de', label: 'German', isAuto: false },
  { code: 'ja', label: 'Japanese', isAuto: false },
  { code: 'ko', label: 'Korean', isAuto: false },
  { code: 'pt', label: 'Portuguese', isAuto: false },
  { code: 'ar', label: 'Arabic', isAuto: false },
  { code: 'ru', label: 'Russian', isAuto: false },
];

interface VideoPlayerViewProps {
  video: VideoItem;
  isPlaying: boolean;
  isMuted: boolean;
  playbackRate: number;
  currentTime: number;
  offlineMode: boolean;
  ambientMode: boolean;
  queue: VideoItem[];
  onTogglePlay: () => void;
  onToggleMute: () => void;
  onChangeSpeed: (rate: number) => void;
  onSeekRelative: (delta: number) => void;
  onSeekAbsolute: (sec: number) => void;
  onDetachPip: () => void;
  onClose: () => void;
  onDownload: (video: VideoItem, quality: string) => void;
  onAddToPlaylist: (video: VideoItem) => void;
  onPlayFromQueue: (video: VideoItem) => void;
  onOpenChannel: (channelName: string) => void;
}

function formatClock(sec: number): string {
  const safe = Math.max(0, Math.floor(sec));
  const h = Math.floor(safe / 3600);
  const m = Math.floor((safe % 3600) / 60);
  const s = safe % 60;
  if (h > 0) return `${h}:${String(m).padStart(2, '0')}:${String(s).padStart(2, '0')}`;
  return `${m}:${String(s).padStart(2, '0')}`;
}

function formatCompactCount(n: number): string {
  if (!Number.isFinite(n) || n <= 0) return '0';
  if (n >= 1_000_000_000) return `${(n / 1_000_000_000).toFixed(1).replace(/\.0$/, '')}B`;
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1).replace(/\.0$/, '')}M`;
  if (n >= 1_000) return `${(n / 1_000).toFixed(1).replace(/\.0$/, '')}K`;
  return String(Math.round(n));
}

export function VideoPlayerView({
  video,
  isPlaying,
  isMuted,
  playbackRate,
  currentTime,
  offlineMode,
  ambientMode,
  queue,
  onTogglePlay,
  onToggleMute,
  onChangeSpeed,
  onSeekRelative,
  onSeekAbsolute,
  onDetachPip,
  onClose,
  onDownload,
  onAddToPlaylist,
  onPlayFromQueue,
  onOpenChannel,
}: VideoPlayerViewProps) {
  const [formats, setFormats] = useState<StreamFormat[]>([]);
  const [selectedItag, setSelectedItag] = useState<number | null>(null);
  const [captionTracks, setCaptionTracks] = useState<CaptionTrackOption[]>([]);
  const [selectedLang, setSelectedLang] = useState<string>('off');
  const [embedStartSec, setEmbedStartSec] = useState<number>(0);
  const [description, setDescription] = useState<string>(video.description);
  const [theaterMode, setTheaterMode] = useState(false);

  // Live engagement state (likes, dislikes, comments)
  const [engagement, setEngagement] = useState<VideoEngagement | null>(null);
  const [engagementLoading, setEngagementLoading] = useState(false);
  const [userVote, setUserVote] = useState<-1 | 0 | 1>(0);

  // Custom zero-external-link YouTube IFrame controller state
  const iframeRef = useRef<HTMLIFrameElement>(null);
  const playerBoxRef = useRef<HTMLDivElement>(null);
  const [ytPlaying, setYtPlaying] = useState(true);
  const [ytTime, setYtTime] = useState(0);
  const [ytDuration, setYtDuration] = useState(video.durationSeconds || 0);
  const [volume, setVolume] = useState(100);
  const [hudVisible, setHudVisible] = useState(true);
  const hudTimerRef = useRef<number | null>(null);

  const postYtCommand = useCallback((func: string, args: unknown[] = []) => {
    const win = iframeRef.current?.contentWindow;
    if (!win) return;
    win.postMessage(JSON.stringify({ event: 'command', func, args }), '*');
  }, []);

  const revealHud = useCallback(() => {
    setHudVisible(true);
    if (hudTimerRef.current) window.clearTimeout(hudTimerRef.current);
    hudTimerRef.current = window.setTimeout(() => {
      setHudVisible(false);
    }, 2800);
  }, []);

  useEffect(() => {
    return () => {
      if (hudTimerRef.current) window.clearTimeout(hudTimerRef.current);
    };
  }, []);

  // Listen to YouTube IFrame postMessage telemetry (syncs play state, time, duration)
  useEffect(() => {
    if (offlineMode) return;
    setYtPlaying(true);
    setYtTime(0);
    setYtDuration(video.durationSeconds || 0);

    const onMessage = (event: MessageEvent) => {
      if (typeof event.data !== 'string') return;
      if (
        !event.origin.includes('youtube-nocookie.com') &&
        !event.origin.includes('youtube.com')
      ) {
        return;
      }
      try {
        const msg = JSON.parse(event.data) as {
          event?: string;
          info?: {
            playerState?: number;
            currentTime?: number;
            duration?: number;
          };
        };
        if (msg.event === 'infoDelivery' && msg.info) {
          if (typeof msg.info.currentTime === 'number' && Number.isFinite(msg.info.currentTime)) {
            setYtTime(msg.info.currentTime);
          }
          if (
            typeof msg.info.duration === 'number' &&
            Number.isFinite(msg.info.duration) &&
            msg.info.duration > 0
          ) {
            setYtDuration(msg.info.duration);
          }
          if (typeof msg.info.playerState === 'number') {
            if (msg.info.playerState === 1) setYtPlaying(true);
            else if (msg.info.playerState === 2 || msg.info.playerState === 0) setYtPlaying(false);
          }
        }
      } catch {
        // Ignore unrelated postMessage frames
      }
    };

    window.addEventListener('message', onMessage);
    return () => window.removeEventListener('message', onMessage);
  }, [video.id, video.durationSeconds, offlineMode]);

  // Sync mute & playback speed changes into iframe
  useEffect(() => {
    if (offlineMode) return;
    postYtCommand(isMuted ? 'mute' : 'unMute');
  }, [isMuted, offlineMode, postYtCommand]);

  useEffect(() => {
    if (offlineMode) return;
    postYtCommand('setPlaybackRate', [playbackRate]);
  }, [playbackRate, offlineMode, postYtCommand]);

  // Fetch stream formats, real caption tracks + full description
  useEffect(() => {
    setDescription(video.description);
    setFormats([]);
    setSelectedItag(null);
    setCaptionTracks([]);
    setSelectedLang('off');
    setEmbedStartSec(0);
    if (offlineMode) return;

    let cancelled = false;
    fetch(`/api/innertube/player?videoId=${encodeURIComponent(video.id)}`)
      .then((res) => res.json())
      .then((data) => {
        if (cancelled) return;
        if (Array.isArray(data.formats) && data.formats.length > 0) {
          setFormats(data.formats);
          setSelectedItag(data.formats[0].itag);
        }
        if (Array.isArray(data.captionTracks) && data.captionTracks.length > 0) {
          setCaptionTracks(data.captionTracks as CaptionTrackOption[]);
        }
        if (data.videoDetails?.shortDescription) {
          setDescription(data.videoDetails.shortDescription);
        }
        if (data.videoDetails?.lengthSeconds > 0) {
          setYtDuration((prev) => prev || data.videoDetails.lengthSeconds);
        }
      })
      .catch(() => {});

    return () => {
      cancelled = true;
    };
  }, [video, offlineMode]);

  // Fetch live Likes, Dislikes & Real YouTube Comments
  useEffect(() => {
    setUserVote(0);
    setEngagement(null);
    if (offlineMode) {
      setEngagementLoading(false);
      return;
    }

    let cancelled = false;
    setEngagementLoading(true);
    fetch(`/api/innertube/engagement?videoId=${encodeURIComponent(video.id)}`)
      .then((res) => res.json())
      .then((data: VideoEngagement) => {
        if (cancelled) return;
        setEngagement(data);
      })
      .catch(() => {})
      .finally(() => {
        if (!cancelled) setEngagementLoading(false);
      });

    return () => {
      cancelled = true;
    };
  }, [video.id, offlineMode]);

  const handleTogglePlay = () => {
    revealHud();
    if (offlineMode) {
      onTogglePlay();
      return;
    }
    if (ytPlaying) {
      postYtCommand('pauseVideo');
      setYtPlaying(false);
    } else {
      postYtCommand('playVideo');
      setYtPlaying(true);
    }
  };

  const handleSeekRelative = (delta: number) => {
    revealHud();
    if (offlineMode) {
      onSeekRelative(delta);
      return;
    }
    const maxDur = Math.max(1, ytDuration || video.durationSeconds || 600);
    const next = Math.min(maxDur, Math.max(0, ytTime + delta));
    setYtTime(next);
    postYtCommand('seekTo', [next, true]);
  };

  const handleSeekAbsolute = (sec: number) => {
    revealHud();
    if (offlineMode) {
      onSeekAbsolute(sec);
      return;
    }
    setYtTime(sec);
    postYtCommand('seekTo', [sec, true]);
  };

  const handleVolumeChange = (nextVol: number) => {
    setVolume(nextVol);
    if (!offlineMode) {
      postYtCommand('setVolume', [nextVol]);
      if (nextVol > 0 && isMuted) {
        onToggleMute();
      }
    }
  };

  const handleFullscreen = () => {
    const el = playerBoxRef.current;
    if (!el) return;
    if (document.fullscreenElement) {
      void document.exitFullscreen();
    } else {
      void el.requestFullscreen?.();
    }
  };

  const activeFormat = formats.find((f) => f.itag === selectedItag) ?? formats[0] ?? null;
  const effectivePlaying = offlineMode ? isPlaying : ytPlaying;
  const effectiveTime = offlineMode ? currentTime : ytTime;
  const totalDuration = Math.max(
    1,
    (offlineMode ? video.durationSeconds : ytDuration) || video.durationSeconds || 600
  );
  const progressPct = Math.min(100, (effectiveTime / totalDuration) * 100);
  const upNext = queue.filter((q) => q.id !== video.id).slice(0, 8);

  const displayedLikes = engagement
    ? engagement.likes > 0
      ? formatCompactCount(engagement.likes + (userVote === 1 ? 1 : 0))
      : engagement.likeText
    : engagementLoading
      ? '...'
      : '—';

  const displayedDislikes = engagement
    ? engagement.dislikes > 0
      ? formatCompactCount(engagement.dislikes + (userVote === -1 ? 1 : 0))
      : engagement.dislikeText
    : engagementLoading
      ? '...'
      : '—';

  const likeRatioPct = (() => {
    if (!engagement) return 92;
    const l = engagement.likes + (userVote === 1 ? 1 : 0);
    const d = engagement.dislikes + (userVote === -1 ? 1 : 0);
    if (l + d <= 0) return Math.round(engagement.likeRatio * 100);
    return Math.round((l / (l + d)) * 100);
  })();

  const comments: VideoComment[] = engagement?.comments ?? [];

  return (
    <div className="space-y-5 pb-10">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <button
          type="button"
          onClick={onClose}
          className="glass-panel inline-flex items-center gap-2 rounded-xl px-4 py-2 text-xs font-semibold text-slate-200 hover:text-white hover:bg-white/10 transition-colors cursor-pointer"
        >
          <ArrowLeft className="h-4 w-4" />
          <span>Back</span>
        </button>

        <div className="flex items-center gap-2">
          <button
            type="button"
            onClick={() => setTheaterMode((t) => !t)}
            className="glass-panel inline-flex items-center gap-1.5 rounded-xl px-3.5 py-2 text-xs font-medium text-slate-200 hover:text-white hover:bg-white/10 transition-colors cursor-pointer"
          >
            <Maximize2 className="h-3.5 w-3.5" />
            <span>{theaterMode ? 'Standard' : 'Theater'}</span>
          </button>

          <button
            type="button"
            onClick={onDetachPip}
            className="inline-flex items-center gap-1.5 rounded-xl px-4 py-2 text-xs font-semibold text-white transition-opacity hover:opacity-90 cursor-pointer"
            style={{ backgroundColor: 'var(--at-accent)' }}
          >
            <PictureInPicture2 className="h-3.5 w-3.5" />
            <span>PiP</span>
          </button>
        </div>
      </div>

      <div
        className={`grid gap-6 ${
          theaterMode || upNext.length === 0
            ? 'grid-cols-1'
            : 'grid-cols-1 xl:grid-cols-[minmax(0,1fr)_340px]'
        }`}
      >
        <div className="space-y-5">
          {/* Player Viewport with Settings-controlled Ambient Mode Glow & Zero External Browser Links */}
          <div className="relative">
            {ambientMode && (
              <div
                aria-hidden="true"
                className="pointer-events-none absolute -inset-6 -z-10 overflow-hidden rounded-[40px] opacity-65 transition-opacity duration-500"
              >
                <img
                  src={video.thumbnailUrl}
                  alt=""
                  referrerPolicy="no-referrer"
                  className="h-full w-full scale-125 object-cover blur-[72px] saturate-150"
                />
              </div>
            )}

            <div
              ref={playerBoxRef}
              onMouseMove={revealHud}
              onMouseLeave={() => {
                if (effectivePlaying) setHudVisible(false);
              }}
              className="group relative aspect-video w-full overflow-hidden rounded-2xl border border-white/10 bg-black shadow-2xl select-none"
            >
              {!offlineMode ? (
                <iframe
                  ref={iframeRef}
                  key={`${video.id}-${selectedLang}`}
                  src={`https://www.youtube-nocookie.com/embed/${video.id}?autoplay=1&controls=0&rel=0&modestbranding=1&iv_load_policy=3&fs=0&disablekb=1&playsinline=1&enablejsapi=1&mute=${
                    isMuted ? 1 : 0
                  }${embedStartSec > 0 ? `&start=${Math.floor(embedStartSec)}` : ''}${
                    selectedLang !== 'off'
                      ? `&hl=${encodeURIComponent(selectedLang)}&cc_lang_pref=${encodeURIComponent(
                          selectedLang
                        )}&cc_load_policy=1`
                      : '&cc_load_policy=0'
                  }`}
                  title={video.title}
                  allow="accelerometer; autoplay; clipboard-write; encrypted-media; gyroscope; picture-in-picture"
                  onLoad={() => {
                    const win = iframeRef.current?.contentWindow;
                    if (win) {
                      win.postMessage(
                        JSON.stringify({ event: 'listening', id: 1, channel: 'widget' }),
                        '*'
                      );
                      if (selectedLang !== 'off') {
                        win.postMessage(
                          JSON.stringify({
                            event: 'command',
                            func: 'loadModule',
                            args: ['captions'],
                          }),
                          '*'
                        );
                        win.postMessage(
                          JSON.stringify({
                            event: 'command',
                            func: 'setOption',
                            args: ['captions', 'track', { languageCode: selectedLang }],
                          }),
                          '*'
                        );
                      }
                    }
                  }}
                  className="pointer-events-none h-full w-full border-0"
                />
              ) : (
                <img
                  src={video.thumbnailUrl}
                  alt={video.title}
                  referrerPolicy="no-referrer"
                  className="h-full w-full object-cover"
                />
              )}

              {/* Click-capture surface: toggles play/pause & fullscreen — YouTube's external top channel/logo bar can NEVER be clicked or open a browser */}
              <div
                onClick={handleTogglePlay}
                onDoubleClick={handleFullscreen}
                className={`absolute inset-0 transition-colors duration-200 cursor-pointer ${
                  !effectivePlaying ? 'bg-black/45' : 'bg-transparent'
                }`}
              />

              {/* Subtle top mask when paused so YouTube's native external-link title/channel bar is cleanly hidden */}
              {!effectivePlaying && (
                <div
                  aria-hidden="true"
                  className="pointer-events-none absolute inset-x-0 top-0 h-20 bg-gradient-to-b from-black/95 via-black/75 to-transparent"
                />
              )}

              {/* Center Play Button when paused */}
              {!effectivePlaying && (
                <button
                  type="button"
                  onClick={handleTogglePlay}
                  aria-label="Play"
                  className="absolute left-1/2 top-1/2 -translate-x-1/2 -translate-y-1/2 flex h-16 w-16 items-center justify-center rounded-full border border-white/25 bg-black/65 backdrop-blur-md text-white transition-transform hover:scale-105 cursor-pointer"
                >
                  <Play className="h-7 w-7 fill-current ml-0.5" />
                </button>
              )}

              {/* WinTube Native Glass Transport HUD */}
              <div
                onClick={(e) => e.stopPropagation()}
                className={`absolute bottom-3 left-3 right-3 glass-panel rounded-2xl p-3 space-y-2.5 transition-opacity duration-200 ${
                  hudVisible || !effectivePlaying
                    ? 'opacity-100'
                    : 'opacity-0 pointer-events-none'
                }`}
              >
                <div
                  role="slider"
                  aria-label="Seek"
                  aria-valuemin={0}
                  aria-valuemax={Math.floor(totalDuration)}
                  aria-valuenow={Math.floor(effectiveTime)}
                  tabIndex={0}
                  onClick={(e) => {
                    const rect = e.currentTarget.getBoundingClientRect();
                    const ratio = Math.min(1, Math.max(0, (e.clientX - rect.left) / rect.width));
                    handleSeekAbsolute(ratio * totalDuration);
                  }}
                  className="h-1.5 w-full cursor-pointer rounded-full bg-white/20 hover:h-2 transition-all"
                >
                  <div
                    className="h-full rounded-full"
                    style={{ width: `${progressPct}%`, backgroundColor: 'var(--at-accent)' }}
                  />
                </div>

                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex items-center gap-2">
                    <button
                      type="button"
                      onClick={handleTogglePlay}
                      className="inline-flex items-center gap-1.5 rounded-lg px-3 py-1.5 text-xs font-semibold text-white cursor-pointer"
                      style={{ backgroundColor: 'var(--at-accent)' }}
                    >
                      {effectivePlaying ? (
                        <Pause className="h-3.5 w-3.5 fill-current" />
                      ) : (
                        <Play className="h-3.5 w-3.5 fill-current" />
                      )}
                      <span>{effectivePlaying ? 'Pause' : 'Play'}</span>
                    </button>

                    <button
                      type="button"
                      onClick={() => handleSeekRelative(-10)}
                      className="rounded-lg bg-white/10 p-1.5 text-slate-200 hover:bg-white/20 cursor-pointer"
                      title="Back 10s"
                    >
                      <RotateCcw className="h-3.5 w-3.5" />
                    </button>
                    <button
                      type="button"
                      onClick={() => handleSeekRelative(10)}
                      className="rounded-lg bg-white/10 p-1.5 text-slate-200 hover:bg-white/20 cursor-pointer"
                      title="Forward 10s"
                    >
                      <RotateCw className="h-3.5 w-3.5" />
                    </button>

                    <span className="font-mono text-xs tabular-nums text-slate-200">
                      {formatClock(effectiveTime)} / {formatClock(totalDuration)}
                    </span>
                  </div>

                  <div className="flex items-center gap-2">
                    <button
                      type="button"
                      onClick={onToggleMute}
                      className="rounded-lg bg-white/10 p-1.5 text-slate-200 hover:bg-white/20 cursor-pointer"
                      title={isMuted ? 'Unmute' : 'Mute'}
                    >
                      {isMuted || volume === 0 ? (
                        <VolumeX className="h-3.5 w-3.5" />
                      ) : (
                        <Volume2 className="h-3.5 w-3.5" />
                      )}
                    </button>

                    <input
                      type="range"
                      min={0}
                      max={100}
                      value={isMuted ? 0 : volume}
                      onChange={(e) => handleVolumeChange(Number(e.target.value))}
                      aria-label="Volume"
                      className="hidden sm:block w-16 accent-white cursor-pointer"
                    />

                    <div className="hidden md:flex items-center gap-1">
                      {[1, 1.25, 1.5, 2].map((rate) => (
                        <button
                          key={rate}
                          type="button"
                          onClick={() => onChangeSpeed(rate)}
                          className={`rounded-lg px-2 py-1 font-mono text-[11px] tabular-nums cursor-pointer ${
                            playbackRate === rate
                              ? 'bg-white/20 text-white'
                              : 'text-slate-400 hover:text-white'
                          }`}
                        >
                          {rate}x
                        </button>
                      ))}
                    </div>

                    <button
                      type="button"
                      onClick={handleFullscreen}
                      className="rounded-lg bg-white/10 p-1.5 text-slate-200 hover:bg-white/20 cursor-pointer"
                      title="Fullscreen"
                    >
                      <Maximize className="h-3.5 w-3.5" />
                    </button>
                  </div>
                </div>
              </div>
            </div>
          </div>

          {/* Title, Channel Button (In-App), Like / Dislike Counter & Actions */}
          <div className="flex flex-col gap-4 lg:flex-row lg:items-start lg:justify-between">
            <div className="space-y-2">
              <h1 className="font-display text-xl font-bold leading-snug text-white">
                {video.title}
              </h1>
              <div className="flex flex-wrap items-center gap-2.5 text-xs text-slate-400">
                {video.channel ? (
                  <button
                    type="button"
                    onClick={() => onOpenChannel(video.channel)}
                    className="rounded-xl bg-white/10 px-3 py-1.5 font-semibold text-white hover:bg-white/20 transition-colors cursor-pointer"
                    title={`Open ${video.channel} channel in-app`}
                  >
                    {video.channel}
                  </button>
                ) : null}
                {video.views && (
                  <>
                    <span aria-hidden="true">·</span>
                    <span className="tabular-nums">{video.views}</span>
                  </>
                )}
                {video.publishedText && (
                  <>
                    <span aria-hidden="true">·</span>
                    <span>{video.publishedText}</span>
                  </>
                )}
              </div>
            </div>

            <div className="flex flex-wrap items-center gap-2.5 shrink-0">
              {/* Interactive Like / Dislike Counter with Live Ratio Bar */}
              <div className="flex flex-col gap-1">
                <div className="glass-panel inline-flex items-center overflow-hidden rounded-xl border border-white/15">
                  <button
                    type="button"
                    onClick={() => setUserVote((v) => (v === 1 ? 0 : 1))}
                    className={`inline-flex items-center gap-1.5 px-3.5 py-2 text-xs font-semibold transition-colors cursor-pointer ${
                      userVote === 1
                        ? 'text-white'
                        : 'text-slate-200 hover:bg-white/10 hover:text-white'
                    }`}
                    style={userVote === 1 ? { backgroundColor: 'var(--at-accent-soft)' } : undefined}
                    title="Like"
                  >
                    <ThumbsUp
                      className="h-3.5 w-3.5"
                      style={userVote === 1 ? { color: 'var(--at-accent-text)' } : undefined}
                    />
                    <span className="font-mono tabular-nums">{displayedLikes}</span>
                  </button>

                  <span className="h-5 w-px bg-white/15" aria-hidden="true" />

                  <button
                    type="button"
                    onClick={() => setUserVote((v) => (v === -1 ? 0 : -1))}
                    className={`inline-flex items-center gap-1.5 px-3.5 py-2 text-xs font-semibold transition-colors cursor-pointer ${
                      userVote === -1
                        ? 'bg-rose-500/20 text-rose-300'
                        : 'text-slate-300 hover:bg-white/10 hover:text-white'
                    }`}
                    title="Dislike"
                  >
                    <ThumbsDown className="h-3.5 w-3.5" />
                    <span className="font-mono tabular-nums">{displayedDislikes}</span>
                  </button>
                </div>

                <div className="h-1 w-full overflow-hidden rounded-full bg-white/15">
                  <div
                    className="h-full transition-all duration-300"
                    style={{
                      width: `${likeRatioPct}%`,
                      backgroundColor: 'var(--at-accent)',
                    }}
                  />
                </div>
              </div>

              {!offlineMode && (
                <div className="glass-panel inline-flex items-center gap-1.5 rounded-xl px-2.5 py-1.5">
                  <Languages className="h-3.5 w-3.5 text-slate-400 shrink-0" />
                  <select
                    aria-label="Captions and player language"
                    title="Change captions and player language"
                    value={selectedLang}
                    onChange={(e) => {
                      const next = e.target.value;
                      setEmbedStartSec(Math.floor(ytTime));
                      setSelectedLang(next);
                    }}
                    className="bg-transparent text-xs text-white focus:outline-none cursor-pointer max-w-[165px]"
                  >
                    <option value="off" className="bg-slate-900">
                      Captions: Off
                    </option>
                    {(captionTracks.length > 0 ? captionTracks : FALLBACK_PLAYER_LANGUAGES).map(
                      (track, idx) => (
                        <option
                          key={`${track.code}-${idx}`}
                          value={track.code}
                          className="bg-slate-900"
                        >
                          {track.label}
                        </option>
                      )
                    )}
                  </select>
                </div>
              )}

              {formats.length > 0 && (
                <select
                  aria-label="Stream quality"
                  value={activeFormat?.itag ?? ''}
                  onChange={(e) => setSelectedItag(Number(e.target.value))}
                  className="glass-panel rounded-xl px-3 py-2 font-mono text-xs text-white focus:outline-none cursor-pointer"
                >
                  {formats.map((f, i) => (
                    <option key={`${f.itag}-${i}`} value={f.itag} className="bg-slate-900">
                      {f.qualityLabel} ({f.mimeType})
                    </option>
                  ))}
                </select>
              )}

              <button
                type="button"
                onClick={() => onAddToPlaylist(video)}
                className="glass-panel inline-flex items-center gap-1.5 rounded-xl px-3.5 py-2 text-xs font-semibold text-slate-100 hover:bg-white/15 cursor-pointer"
              >
                <Plus className="h-3.5 w-3.5" />
                <span>Playlist</span>
              </button>
              <button
                type="button"
                onClick={() => onDownload(video, activeFormat?.qualityLabel || '1080p')}
                className="glass-panel inline-flex items-center gap-1.5 rounded-xl px-3.5 py-2 text-xs font-semibold text-slate-100 hover:bg-white/15 cursor-pointer"
              >
                <Download className="h-3.5 w-3.5" />
                <span>Download</span>
              </button>
            </div>
          </div>

          {description && (
            <p className="whitespace-pre-line text-xs leading-relaxed text-slate-300 border-t border-white/10 pt-4 max-h-40 overflow-y-auto rail-scroll">
              {description}
            </p>
          )}

          {/* Real YouTube Comments Section */}
          {!offlineMode && (
            <section className="glass-panel rounded-2xl p-5 space-y-4">
              <div className="flex items-center justify-between gap-2">
                <div className="flex items-center gap-2 font-display text-sm font-bold text-white">
                  <MessageSquare className="h-4 w-4 text-slate-400" />
                  <span>
                    Comments
                    {engagement?.commentCountText ? ` · ${engagement.commentCountText}` : ''}
                  </span>
                </div>
                {engagementLoading && (
                  <span className="text-xs text-slate-400">Loading comments...</span>
                )}
              </div>

              {engagementLoading && comments.length === 0 ? (
                <div className="space-y-3">
                  {Array.from({ length: 4 }).map((_, idx) => (
                    <div key={idx} className="flex gap-3 animate-pulse">
                      <div className="h-8 w-8 rounded-full bg-white/10 shrink-0" />
                      <div className="flex-1 space-y-2">
                        <div className="h-3 w-32 rounded bg-white/10" />
                        <div className="h-3 w-5/6 rounded bg-white/5" />
                      </div>
                    </div>
                  ))}
                </div>
              ) : comments.length === 0 ? (
                <p className="text-xs text-slate-400">
                  No comments available for this video.
                </p>
              ) : (
                <div className="space-y-3.5">
                  {comments.map((comment) => (
                    <div
                      key={comment.id}
                      className="flex items-start gap-3 rounded-xl bg-white/[0.025] border border-white/[0.06] p-3"
                    >
                      {comment.avatarUrl ? (
                        <img
                          src={comment.avatarUrl}
                          alt={comment.author}
                          referrerPolicy="no-referrer"
                          loading="lazy"
                          className="h-8 w-8 rounded-full object-cover bg-slate-900 shrink-0"
                        />
                      ) : (
                        <div className="h-8 w-8 rounded-full bg-white/10 shrink-0" />
                      )}

                      <div className="min-w-0 flex-1 space-y-1">
                        <div className="flex flex-wrap items-center gap-2 text-xs">
                          <button
                            type="button"
                            onClick={() => onOpenChannel(comment.author.replace(/^@/, ''))}
                            className="font-semibold text-slate-100 hover:text-white hover:underline cursor-pointer"
                            title={`Open ${comment.author} channel in-app`}
                          >
                            {comment.author}
                          </button>
                          {comment.published && (
                            <span className="text-[11px] text-slate-400">{comment.published}</span>
                          )}
                        </div>

                        <p className="whitespace-pre-line break-words text-xs leading-relaxed text-slate-200">
                          {comment.text}
                        </p>

                        {comment.likes && comment.likes !== '0' && (
                          <div className="inline-flex items-center gap-1 pt-0.5 text-[11px] text-slate-400 font-mono tabular-nums">
                            <ThumbsUp className="h-3 w-3" />
                            <span>{comment.likes}</span>
                          </div>
                        )}
                      </div>
                    </div>
                  ))}
                </div>
              )}
            </section>
          )}
        </div>

        {upNext.length > 0 && !theaterMode && (
          <aside className="space-y-2.5">
            {upNext.map((item) => (
              <div
                key={item.id}
                className="glass-panel flex w-full items-center gap-3 rounded-xl p-2 text-left hover:bg-white/10 transition-colors"
              >
                <button
                  type="button"
                  onClick={() => onPlayFromQueue(item)}
                  className="shrink-0 cursor-pointer"
                >
                  <img
                    src={item.thumbnailUrl}
                    alt={item.title}
                    referrerPolicy="no-referrer"
                    className="h-16 w-28 rounded-lg object-cover bg-slate-950"
                  />
                </button>
                <div className="min-w-0 flex-1 space-y-1">
                  <button
                    type="button"
                    onClick={() => onPlayFromQueue(item)}
                    className="block text-left text-xs font-semibold text-slate-100 hover:text-white line-clamp-2 cursor-pointer"
                  >
                    {item.title}
                  </button>
                  <div className="text-[11px] text-slate-400 truncate">
                    {item.channel ? (
                      <button
                        type="button"
                        onClick={() => onOpenChannel(item.channel)}
                        className="hover:text-white hover:underline cursor-pointer"
                      >
                        {item.channel}
                      </button>
                    ) : null}
                    {item.duration ? ` · ${item.duration}` : ''}
                  </div>
                </div>
              </div>
            ))}
          </aside>
        )}
      </div>
    </div>
  );
}
