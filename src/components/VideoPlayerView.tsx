import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  ArrowLeft,
  Bookmark,
  BookmarkPlus,
  Check,
  ChevronDown,
  ChevronUp,
  Headphones,
  Languages,
  ListPlus,
  Maximize,
  Maximize2,
  MessageSquare,
  Moon,
  Pause,
  PictureInPicture2,
  Play,
  Plus,
  Repeat,
  RotateCcw,
  RotateCw,
  StickyNote,
  ThumbsDown,
  ThumbsUp,
  Trash2,
  Volume2,
  VolumeX,
  X,
} from 'lucide-react';
import type {
  AppSettings,
  CaptionTrackOption,
  SponsorSegment,
  StreamFormat,
  TimestampNote,
  VideoChapter,
  VideoComment,
  VideoEngagement,
  VideoItem,
} from '../types';
import { HoldSlideDownloadButton } from './HoldSlideDownloadButton';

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

const EQ_LABELS = ['Flat', 'Bass', 'Vocal', 'Cinema', 'Night'];
const SPEED_OPTIONS = [0.5, 0.75, 1, 1.25, 1.5, 1.75, 2];

interface VideoPlayerViewProps {
  video: VideoItem;
  isPlaying: boolean;
  isMuted: boolean;
  playbackRate: number;
  currentTime: number;
  offlineMode: boolean;
  settings: AppSettings;
  sleepTimerLabel: string;
  sleepEndOfVideo: boolean;
  explicitQueue: VideoItem[];
  relatedVideos: VideoItem[];
  isSubscribed: (channelKey: string) => boolean;
  onToggleSubscribe: (channel: { id: string; name: string }) => void;
  onTogglePlay: () => void;
  onToggleMute: () => void;
  onSetVolume: (vol01: number) => void;
  onChangeSpeed: (rate: number) => void;
  onSeekRelative: (delta: number) => void;
  onSeekAbsolute: (sec: number) => void;
  onReportTime: (sec: number) => void;
  onCycleSleepTimer: () => void;
  onCycleEqPreset: () => void;
  onToggleCaptionsSetting: (enabled: boolean) => void;
  onAddToQueue: (video: VideoItem) => void;
  onRemoveFromQueue: (idx: number) => void;
  onClearQueue: () => void;
  onPlayNextInQueue: () => void;
  onSleepTimerPause: () => void;
  onDetachPip: () => void;
  onClose: () => void;
  onDownload: (video: VideoItem, quality: string) => void;
  onAddToPlaylist: (video: VideoItem) => void;
  onPlayRelated: (video: VideoItem) => void;
  onOpenChannel: (channelName: string) => void;
  notes: TimestampNote[];
  onAddNote: (videoId: string, seconds: number, label: string) => void;
  onDeleteNote: (noteId: string) => void;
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

function parseTimestampToken(raw: string): number | null {
  const parts = raw.split(':').map((p) => Number(p));
  if (parts.some((n) => !Number.isFinite(n) || n < 0)) return null;
  if (parts.length === 2) {
    const [m, s] = parts;
    if (s >= 60) return null;
    return m * 60 + s;
  }
  if (parts.length === 3) {
    const [h, m, s] = parts;
    if (m >= 60 || s >= 60) return null;
    return h * 3600 + m * 60 + s;
  }
  return null;
}

function parseDescriptionChapters(desc: string, maxDuration: number): VideoChapter[] {
  if (!desc) return [];
  const chapters: VideoChapter[] = [];
  const seen = new Set<number>();
  const re = /(?:^|\s|\()(\d{1,2}:\d{2}(?::\d{2})?)\)?\s*[-–—|•:]?\s*(.+)/;

  for (const line of desc.split('\n')) {
    const trimmed = line.trim();
    if (!trimmed) continue;
    const match = trimmed.match(re);
    if (!match) continue;
    const timeText = match[1];
    const secs = parseTimestampToken(timeText);
    if (secs === null || (maxDuration > 0 && secs >= maxDuration)) continue;
    if (seen.has(secs)) continue;
    const title = match[2].replace(/^[\s\-–—|:•]+/, '').trim();
    if (!title || title.length > 90) continue;
    seen.add(secs);
    chapters.push({ title, startSecs: secs, timeText });
  }

  chapters.sort((a, b) => a.startSecs - b.startSecs);
  return chapters.slice(0, 40);
}

function sponsorCategoryColor(category: string): string {
  if (category === 'sponsor') return '#22c55e';
  if (category === 'selfpromo') return '#f59e0b';
  return '#38bdf8';
}

function sponsorCategoryLabel(category: string): string {
  switch (category) {
    case 'sponsor':
      return 'Sponsor';
    case 'intro':
      return 'Intro';
    case 'outro':
      return 'Outro';
    case 'selfpromo':
      return 'Self-Promo';
    case 'interaction':
      return 'Interaction Reminder';
    default:
      return 'Segment';
  }
}

export function VideoPlayerView({
  video,
  isPlaying,
  isMuted,
  playbackRate,
  currentTime,
  offlineMode,
  settings,
  sleepTimerLabel,
  sleepEndOfVideo,
  explicitQueue,
  relatedVideos,
  isSubscribed,
  onToggleSubscribe,
  onTogglePlay,
  onToggleMute,
  onSetVolume,
  onChangeSpeed,
  onSeekRelative,
  onSeekAbsolute,
  onReportTime,
  onCycleSleepTimer,
  onCycleEqPreset,
  onToggleCaptionsSetting,
  onAddToQueue,
  onRemoveFromQueue,
  onClearQueue,
  onPlayNextInQueue,
  onSleepTimerPause,
  onDetachPip,
  onClose,
  onDownload,
  onAddToPlaylist,
  onPlayRelated,
  onOpenChannel,
  notes,
  onAddNote,
  onDeleteNote,
}: VideoPlayerViewProps) {
  const [formats, setFormats] = useState<StreamFormat[]>([]);
  const [selectedItag, setSelectedItag] = useState<number | null>(null);
  const [selectedAudioIdx, setSelectedAudioIdx] = useState(0);
  const [captionTracks, setCaptionTracks] = useState<CaptionTrackOption[]>([]);
  const [selectedLang, setSelectedLang] = useState<string>(
    settings.captionsEnabled ? 'en' : 'off'
  );
  const [embedStartSec, setEmbedStartSec] = useState<number>(Math.floor(currentTime));
  const [description, setDescription] = useState<string>(video.description);
  const [descriptionExpanded, setDescriptionExpanded] = useState(false);
  const [theaterMode, setTheaterMode] = useState(false);
  const [isFullscreen, setIsFullscreen] = useState(false);
  const [audioOnly, setAudioOnly] = useState(false);

  // SponsorBlock + DeArrow + Loop + A-B Loop + Up Next Countdown
  const [sponsorSegments, setSponsorSegments] = useState<SponsorSegment[]>([]);
  const [dearrowTitle, setDearrowTitle] = useState<string | null>(null);
  const [loopEnabled, setLoopEnabled] = useState(false);
  const [abStart, setAbStart] = useState<number | null>(null);
  const [abEnd, setAbEnd] = useState<number | null>(null);
  const [stageToast, setStageToast] = useState<string | null>(null);
  const [upNextCountdown, setUpNextCountdown] = useState<number>(0);
  const [hoverScrubRatio, setHoverScrubRatio] = useState<number | null>(null);
  const skippedKeysRef = useRef<Set<string>>(new Set());

  // Live engagement state (likes, dislikes, comments)
  const [engagement, setEngagement] = useState<VideoEngagement | null>(null);
  const [engagementLoading, setEngagementLoading] = useState(false);
  const [userVote, setUserVote] = useState<-1 | 0 | 1>(0);

  // Custom zero-external-link YouTube IFrame controller state
  const iframeRef = useRef<HTMLIFrameElement>(null);
  const playerBoxRef = useRef<HTMLDivElement>(null);
  const [ytPlaying, setYtPlaying] = useState(isPlaying);
  const [ytTime, setYtTime] = useState(currentTime);
  const [ytDuration, setYtDuration] = useState(video.durationSeconds || 0);
  const [volume, setVolume] = useState(() =>
    Math.round(Math.min(1, Math.max(0, settings.volume ?? 1)) * 100)
  );
  const volumeRef = useRef(volume);
  volumeRef.current = volume;
  const ytTimeReportedRef = useRef(false);
  const [hudVisible, setHudVisible] = useState(true);
  const hudTimerRef = useRef<number | null>(null);

  // QoL: Hold-to-Boost 2x, edge double-click ripple, and timestamped notes draft
  const [boostActive, setBoostActive] = useState(false);
  const preBoostRateRef = useRef<number>(playbackRate);
  const boostTimerRef = useRef<number | null>(null);
  const boostTriggeredRef = useRef(false);
  const spaceHeldRef = useRef(false);
  const [seekRipple, setSeekRipple] = useState<{ side: 'left' | 'right'; text: string } | null>(null);
  const seekRippleTimerRef = useRef<number | null>(null);
  const [noteInput, setNoteInput] = useState('');

  const showStageToast = useCallback((msg: string) => {
    setStageToast(msg);
  }, []);

  useEffect(() => {
    if (!stageToast) return;
    const t = window.setTimeout(() => setStageToast(null), 2600);
    return () => window.clearTimeout(t);
  }, [stageToast]);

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
      if (boostTimerRef.current) window.clearTimeout(boostTimerRef.current);
      if (seekRippleTimerRef.current) window.clearTimeout(seekRippleTimerRef.current);
    };
  }, []);

  // Track native fullscreen changes
  useEffect(() => {
    const onFs = () => {
      setIsFullscreen(Boolean(document.fullscreenElement));
    };
    document.addEventListener('fullscreenchange', onFs);
    return () => document.removeEventListener('fullscreenchange', onFs);
  }, []);

  // Sync captions setting toggle from SettingsView or HUD CC button
  useEffect(() => {
    if (settings.captionsEnabled && selectedLang === 'off') {
      const nextCode = captionTracks[0]?.code || 'en';
      setEmbedStartSec(Math.floor(ytTime));
      setSelectedLang(nextCode);
    } else if (!settings.captionsEnabled && selectedLang !== 'off') {
      setEmbedStartSec(Math.floor(ytTime));
      setSelectedLang('off');
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [settings.captionsEnabled]);

  // Reset per-video state when switching videos
  useEffect(() => {
    setAbStart(null);
    setAbEnd(null);
    setLoopEnabled(false);
    setUpNextCountdown(0);
    setDearrowTitle(null);
    setSponsorSegments([]);
    setSelectedAudioIdx(0);
    setDescriptionExpanded(false);
    skippedKeysRef.current = new Set();
    ytTimeReportedRef.current = false;
    setEmbedStartSec(Math.floor(currentTime));
    if (currentTime >= 5 && settings.resumePlayback) {
      showStageToast(`Resumed from ${formatClock(currentTime)}`);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [video.id]);

  const effectivePlaying = offlineMode ? isPlaying : ytPlaying;
  const effectiveTime = offlineMode ? currentTime : ytTime;
  const totalDuration = Math.max(
    1,
    (offlineMode ? video.durationSeconds : ytDuration) || video.durationSeconds || 600
  );

  // Report currentTime back to App for resume history & PiP sync (skip initial mount 0)
  useEffect(() => {
    if (!offlineMode && ytTimeReportedRef.current) {
      onReportTime(ytTime);
    }
  }, [ytTime, offlineMode, onReportTime]);

  const handleTogglePlay = useCallback(() => {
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
    onTogglePlay();
  }, [revealHud, offlineMode, onTogglePlay, ytPlaying, postYtCommand]);

  const handleSeekRelative = useCallback(
    (delta: number) => {
      revealHud();
      if (offlineMode) {
        onSeekRelative(delta);
        return;
      }
      const next = Math.min(totalDuration, Math.max(0, ytTime + delta));
      setYtTime(next);
      postYtCommand('seekTo', [next, true]);
    },
    [revealHud, offlineMode, onSeekRelative, totalDuration, ytTime, postYtCommand]
  );

  const handleSeekAbsolute = useCallback(
    (sec: number) => {
      revealHud();
      setUpNextCountdown(0);
      if (offlineMode) {
        onSeekAbsolute(sec);
        return;
      }
      setYtTime(sec);
      postYtCommand('seekTo', [sec, true]);
    },
    [revealHud, offlineMode, onSeekAbsolute, postYtCommand]
  );

  const handleFullscreen = useCallback(() => {
    const el = playerBoxRef.current;
    if (!el) return;
    if (document.fullscreenElement) {
      void document.exitFullscreen();
    } else {
      void el.requestFullscreen?.();
    }
  }, []);

  // Listen to YouTube IFrame postMessage telemetry
  useEffect(() => {
    if (offlineMode) return;
    setYtPlaying(true);
    setYtTime(currentTime);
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
            ytTimeReportedRef.current = true;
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
            else if (msg.info.playerState === 2) setYtPlaying(false);
            else if (msg.info.playerState === 0) {
              setYtPlaying(false);
              if (loopEnabled) {
                postYtCommand('seekTo', [0, true]);
                postYtCommand('playVideo');
                setYtPlaying(true);
              } else if (sleepEndOfVideo) {
                onSleepTimerPause();
                showStageToast('Sleep timer paused playback at end of video');
              } else if (
                settings.autoplayUpNext &&
                (explicitQueue.length > 0 || relatedVideos.some((r) => r.id !== video.id))
              ) {
                setUpNextCountdown(5);
              }
            }
          }
        }
      } catch {
        // Ignore unrelated frames
      }
    };

    window.addEventListener('message', onMessage);
    return () => window.removeEventListener('message', onMessage);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [video.id, offlineMode, loopEnabled, sleepEndOfVideo, settings.autoplayUpNext]);

  // Countdown tick for Auto-Play Up Next overlay
  useEffect(() => {
    if (upNextCountdown <= 0) return;
    const t = window.setTimeout(() => {
      if (upNextCountdown <= 1) {
        setUpNextCountdown(0);
        if (explicitQueue.length > 0) {
          onPlayNextInQueue();
        } else {
          const nextRel = relatedVideos.find((r) => r.id !== video.id);
          if (nextRel) onPlayRelated(nextRel);
        }
      } else {
        setUpNextCountdown((c) => c - 1);
      }
    }, 1000);
    return () => window.clearTimeout(t);
  }, [upNextCountdown, explicitQueue, relatedVideos, video.id, onPlayNextInQueue, onPlayRelated]);

  // Sync mute & playback speed changes into iframe
  useEffect(() => {
    if (offlineMode) return;
    postYtCommand(isMuted ? 'mute' : 'unMute');
  }, [isMuted, offlineMode, postYtCommand]);

  useEffect(() => {
    if (offlineMode) return;
    postYtCommand('setPlaybackRate', [playbackRate]);
  }, [playbackRate, offlineMode, postYtCommand]);

  // Sync external App play/pause transitions (sleep timer, auto-pause, global K) into iframe
  const prevIsPlayingRef = useRef(isPlaying);
  useEffect(() => {
    if (prevIsPlayingRef.current === isPlaying) return;
    prevIsPlayingRef.current = isPlaying;
    if (offlineMode) return;
    if (!isPlaying) {
      postYtCommand('pauseVideo');
      setYtPlaying(false);
    } else {
      postYtCommand('playVideo');
      setYtPlaying(true);
    }
  }, [isPlaying, offlineMode, postYtCommand]);

  const startBoost = useCallback(() => {
    if (!settings.holdBoostEnabled || boostTriggeredRef.current) return;
    boostTriggeredRef.current = true;
    preBoostRateRef.current = playbackRate;
    setBoostActive(true);
    if (!offlineMode) postYtCommand('setPlaybackRate', [2]);
  }, [settings.holdBoostEnabled, playbackRate, offlineMode, postYtCommand]);

  const stopBoost = useCallback(() => {
    if (boostTimerRef.current) {
      window.clearTimeout(boostTimerRef.current);
      boostTimerRef.current = null;
    }
    if (boostTriggeredRef.current) {
      boostTriggeredRef.current = false;
      setBoostActive(false);
      if (!offlineMode) postYtCommand('setPlaybackRate', [preBoostRateRef.current]);
    }
  }, [offlineMode, postYtCommand]);

  const triggerSeekRipple = useCallback((side: 'left' | 'right', text: string) => {
    setSeekRipple({ side, text });
    if (seekRippleTimerRef.current) window.clearTimeout(seekRippleTimerRef.current);
    seekRippleTimerRef.current = window.setTimeout(() => setSeekRipple(null), 650);
  }, []);

  const adjustVolume = useCallback(
    (nextVol: number) => {
      const clamped = Math.min(100, Math.max(0, Math.round(nextVol)));
      setVolume(clamped);
      onSetVolume(clamped / 100);
      if (!offlineMode) {
        postYtCommand('setVolume', [clamped]);
        if (clamped > 0 && isMuted) {
          onToggleMute();
        }
      }
      showStageToast(`Volume: ${clamped}%`);
    },
    [offlineMode, postYtCommand, isMuted, onToggleMute, onSetVolume, showStageToast]
  );

  // Player-specific shortcuts (C, T, F, Left/Right arrows, Up/Down volume, 0-9 seek, Hold Space 2x)
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      const target = e.target as HTMLElement | null;
      const isTyping =
        target &&
        (target.tagName === 'INPUT' ||
          target.tagName === 'TEXTAREA' ||
          target.isContentEditable);
      if (isTyping) return;
      const key = e.key.toLowerCase();

      if (e.key === ' ') {
        e.preventDefault();
        if (e.repeat) return;
        if (settings.holdBoostEnabled) {
          if (!spaceHeldRef.current) {
            spaceHeldRef.current = true;
            boostTimerRef.current = window.setTimeout(() => {
              startBoost();
            }, 280);
          }
        } else {
          handleTogglePlay();
        }
        return;
      }

      if (key === 't' && !e.repeat) {
        e.preventDefault();
        setTheaterMode((t) => !t);
      } else if (key === 'f' && !e.repeat) {
        e.preventDefault();
        handleFullscreen();
      } else if (key === 'c' && !e.repeat) {
        e.preventDefault();
        onToggleCaptionsSetting(!settings.captionsEnabled);
      } else if (e.key === 'ArrowLeft') {
        e.preventDefault();
        handleSeekRelative(-5);
      } else if (e.key === 'ArrowRight') {
        e.preventDefault();
        handleSeekRelative(5);
      } else if (key === 'j') {
        e.preventDefault();
        handleSeekRelative(-10);
      } else if (key === 'l') {
        e.preventDefault();
        handleSeekRelative(10);
      } else if (settings.arrowVolumeEnabled && e.key === 'ArrowUp') {
        e.preventDefault();
        adjustVolume(volumeRef.current + 5);
      } else if (settings.arrowVolumeEnabled && e.key === 'ArrowDown') {
        e.preventDefault();
        adjustVolume(volumeRef.current - 5);
      } else if (
        settings.arrowVolumeEnabled &&
        /^[0-9]$/.test(e.key) &&
        !e.ctrlKey &&
        !e.metaKey &&
        !e.altKey
      ) {
        e.preventDefault();
        const pct = Number(e.key) * 10;
        handleSeekAbsolute((pct / 100) * totalDuration);
        showStageToast(`Jumped to ${pct}%`);
      }
    };

    const onKeyUp = (e: KeyboardEvent) => {
      if (e.key === ' ' && settings.holdBoostEnabled) {
        spaceHeldRef.current = false;
        if (boostTriggeredRef.current) {
          e.preventDefault();
          stopBoost();
        } else {
          if (boostTimerRef.current) {
            window.clearTimeout(boostTimerRef.current);
            boostTimerRef.current = null;
          }
          handleTogglePlay();
        }
      }
    };

    window.addEventListener('keydown', onKeyDown);
    window.addEventListener('keyup', onKeyUp);
    return () => {
      window.removeEventListener('keydown', onKeyDown);
      window.removeEventListener('keyup', onKeyUp);
    };
  }, [
    handleFullscreen,
    handleTogglePlay,
    handleSeekRelative,
    handleSeekAbsolute,
    onToggleCaptionsSetting,
    settings.captionsEnabled,
    settings.holdBoostEnabled,
    settings.arrowVolumeEnabled,
    startBoost,
    stopBoost,
    adjustVolume,
    totalDuration,
    showStageToast,
  ]);

  // Fetch stream formats, real caption tracks + full description
  useEffect(() => {
    setDescription(video.description);
    setFormats([]);
    setSelectedItag(null);
    setCaptionTracks([]);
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
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [video.id, offlineMode]);

  // Fetch SponsorBlock segments & DeArrow clean title
  useEffect(() => {
    if (offlineMode) return;
    let cancelled = false;

    if (settings.sponsorblockEnabled) {
      const cats: string[] = [];
      if (settings.sbSponsor) cats.push('sponsor');
      if (settings.sbIntro) cats.push('intro');
      if (settings.sbOutro) cats.push('outro');
      if (settings.sbSelfpromo) cats.push('selfpromo');
      if (settings.sbInteraction) cats.push('interaction');

      if (cats.length > 0) {
        fetch(
          `/api/sponsorblock?videoId=${encodeURIComponent(video.id)}&categories=${encodeURIComponent(
            cats.join(',')
          )}`
        )
          .then((r) => (r.ok ? r.json() : null))
          .then((data) => {
            if (cancelled || !data || !Array.isArray(data.segments)) return;
            setSponsorSegments(data.segments as SponsorSegment[]);
          })
          .catch(() => {});
      } else {
        setSponsorSegments([]);
      }
    } else {
      setSponsorSegments([]);
    }

    if (settings.dearrowEnabled) {
      fetch(`/api/dearrow?videoId=${encodeURIComponent(video.id)}`)
        .then((r) => (r.ok ? r.json() : null))
        .then((data) => {
          if (cancelled || !data) return;
          if (typeof data.title === 'string' && data.title.trim()) {
            setDearrowTitle(data.title.trim());
          }
        })
        .catch(() => {});
    } else {
      setDearrowTitle(null);
    }

    return () => {
      cancelled = true;
    };
  }, [
    video.id,
    offlineMode,
    settings.sponsorblockEnabled,
    settings.sbSponsor,
    settings.sbIntro,
    settings.sbOutro,
    settings.sbSelfpromo,
    settings.sbInteraction,
    settings.dearrowEnabled,
  ]);

  // Enforce SponsorBlock auto-skip & A-B loop during active playback
  useEffect(() => {
    if (!effectivePlaying) return;

    if (abStart !== null && abEnd !== null && abEnd > abStart && effectiveTime >= abEnd) {
      handleSeekAbsolute(abStart);
      return;
    }

    if (settings.sponsorblockEnabled && sponsorSegments.length > 0) {
      for (const seg of sponsorSegments) {
        const key = `${seg.category}:${seg.startSecs.toFixed(1)}`;
        if (
          !skippedKeysRef.current.has(key) &&
          effectiveTime >= seg.startSecs &&
          effectiveTime < seg.endSecs - 0.5
        ) {
          skippedKeysRef.current.add(key);
          const savedSecs = Math.max(1, Math.round(seg.endSecs - seg.startSecs));
          handleSeekAbsolute(seg.endSecs);
          showStageToast(`Skipped ${sponsorCategoryLabel(seg.category)} (+${savedSecs}s)`);
          break;
        }
      }
    }
  }, [
    effectiveTime,
    effectivePlaying,
    abStart,
    abEnd,
    settings.sponsorblockEnabled,
    sponsorSegments,
    handleSeekAbsolute,
    showStageToast,
  ]);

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

  const handleVolumeChange = (nextVol: number) => {
    const clamped = Math.min(100, Math.max(0, Math.round(nextVol)));
    setVolume(clamped);
    onSetVolume(clamped / 100);
    if (!offlineMode) {
      postYtCommand('setVolume', [clamped]);
      if (clamped > 0 && isMuted) {
        onToggleMute();
      }
    }
  };

  const handleCycleSpeed = () => {
    const idx = SPEED_OPTIONS.findIndex((s) => Math.abs(s - playbackRate) < 0.01);
    const next = SPEED_OPTIONS[(idx + 1) % SPEED_OPTIONS.length];
    onChangeSpeed(next);
  };

  const handleCycleAbLoop = () => {
    if (abStart === null) {
      setAbStart(effectiveTime);
      setAbEnd(null);
      showStageToast(`Loop A set at ${formatClock(effectiveTime)}`);
    } else if (abEnd === null) {
      if (effectiveTime > abStart + 1) {
        setAbEnd(effectiveTime);
        showStageToast(`A–B Loop: ${formatClock(abStart)} → ${formatClock(effectiveTime)}`);
      } else {
        setAbStart(null);
        setAbEnd(null);
        showStageToast('Loop B must be after A — cleared');
      }
    } else {
      setAbStart(null);
      setAbEnd(null);
      showStageToast('A–B Loop cleared');
    }
  };

  const chapters = useMemo(
    () => parseDescriptionChapters(description, totalDuration),
    [description, totalDuration]
  );

  const activeChapter = useMemo(() => {
    let curr: VideoChapter | null = null;
    for (const ch of chapters) {
      if (ch.startSecs <= effectiveTime) curr = ch;
      else break;
    }
    return curr;
  }, [chapters, effectiveTime]);

  const hoverSecs = hoverScrubRatio !== null ? hoverScrubRatio * totalDuration : null;
  const hoverChapter = useMemo(() => {
    if (hoverSecs === null) return null;
    let curr: VideoChapter | null = null;
    for (const ch of chapters) {
      if (ch.startSecs <= hoverSecs) curr = ch;
      else break;
    }
    return curr;
  }, [chapters, hoverSecs]);

  const activeFormat = formats.find((f) => f.itag === selectedItag) ?? formats[0] ?? null;
  const progressPct = Math.min(100, (effectiveTime / totalDuration) * 100);
  const upNext = relatedVideos.filter((q) => q.id !== video.id).slice(0, 10);
  const upNextTitle = explicitQueue[0]?.title || upNext[0]?.title || '';

  const abLoopLabel =
    abStart === null
      ? 'A-B'
      : abEnd === null
        ? `A: ${formatClock(abStart)}`
        : `${formatClock(abStart)}→${formatClock(abEnd)}`;

  const eqLabel = EQ_LABELS[settings.eqPreset] ?? 'Flat';
  const displayedTitle = settings.dearrowEnabled && dearrowTitle ? dearrowTitle : video.title;
  const subscribed = video.channel ? isSubscribed(video.channel) : false;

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

  const audioOptions = useMemo(() => {
    const base = [{ label: 'Original', lang: 'default' }];
    if (captionTracks.length > 0) {
      return [
        ...base,
        ...captionTracks.slice(0, 3).map((t) => ({
          label: t.label,
          lang: t.code,
        })),
      ];
    }
    return base;
  }, [captionTracks]);

  const playerStageEl = (
    <div className="relative">
      {settings.ambientMode && (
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
            src={`https://www.youtube-nocookie.com/embed/${video.id}?autoplay=${
              ytPlaying ? 1 : 0
            }&controls=0&rel=0&modestbranding=1&iv_load_policy=3&fs=0&disablekb=1&playsinline=1&enablejsapi=1&mute=${
              isMuted ? 1 : 0
            }${embedStartSec > 0 ? `&start=${Math.floor(embedStartSec)}` : ''}${
              selectedLang !== 'off'
                ? `&hl=${encodeURIComponent(selectedLang)}&cc_lang_pref=${encodeURIComponent(
                    selectedLang
                  )}&cc_load_policy=1`
                : '&cc_load_policy=0'
            }`}
            title={displayedTitle}
            allow="accelerometer; autoplay; clipboard-write; encrypted-media; gyroscope; picture-in-picture"
            onLoad={() => {
              const win = iframeRef.current?.contentWindow;
              if (win) {
                win.postMessage(
                  JSON.stringify({ event: 'listening', id: 1, channel: 'widget' }),
                  '*'
                );
                postYtCommand('setVolume', [volumeRef.current]);
                postYtCommand('setPlaybackRate', [playbackRate]);
                postYtCommand(isMuted ? 'mute' : 'unMute');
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
            alt={displayedTitle}
            referrerPolicy="no-referrer"
            className="h-full w-full object-cover"
          />
        )}

        {/* Audio-Only Clean Studio Cover Mode */}
        {audioOnly && (
          <div className="pointer-events-none absolute inset-0 flex flex-col items-center justify-center gap-4 bg-[#07090f]/95 backdrop-blur-xl px-6 text-center">
            <img
              src={video.thumbnailUrl}
              alt={displayedTitle}
              referrerPolicy="no-referrer"
              className="h-32 w-56 rounded-2xl border border-white/15 object-cover shadow-2xl"
            />
            <div className="space-y-1 max-w-md">
              <div
                className="inline-flex items-center gap-1.5 rounded-full border px-3 py-0.5 text-[11px] font-bold text-white"
                style={{ backgroundColor: 'var(--at-accent-soft)', borderColor: 'var(--at-accent)' }}
              >
                <Headphones className="h-3 w-3" />
                <span>Audio Only · EQ: {eqLabel}</span>
              </div>
              <p className="text-sm font-bold text-white line-clamp-1">{displayedTitle}</p>
              <p className="text-xs text-slate-400">{video.channel}</p>
            </div>
          </div>
        )}

        {/* Click-capture surface: hold for 2x boost, double-click edges to seek, scroll wheel volume */}
        <div
          onPointerDown={(e) => {
            if (!settings.holdBoostEnabled || e.button !== 0) return;
            boostTimerRef.current = window.setTimeout(() => {
              startBoost();
            }, 320);
          }}
          onPointerUp={() => {
            if (boostTriggeredRef.current) {
              stopBoost();
              return;
            }
            if (boostTimerRef.current) {
              window.clearTimeout(boostTimerRef.current);
              boostTimerRef.current = null;
            }
            handleTogglePlay();
          }}
          onPointerLeave={() => stopBoost()}
          onPointerCancel={() => stopBoost()}
          onDoubleClick={(e) => {
            if (settings.doubleClickSeekEnabled) {
              const rect = e.currentTarget.getBoundingClientRect();
              const ratio = (e.clientX - rect.left) / Math.max(1, rect.width);
              if (ratio < 0.33) {
                handleSeekRelative(-10);
                triggerSeekRipple('left', '« 10s');
                return;
              }
              if (ratio > 0.67) {
                handleSeekRelative(10);
                triggerSeekRipple('right', '10s »');
                return;
              }
            }
            handleFullscreen();
          }}
          onWheel={(e) => {
            if (!settings.arrowVolumeEnabled) return;
            if (Math.abs(e.deltaY) < 4) return;
            e.preventDefault();
            adjustVolume(volume + (e.deltaY < 0 ? 5 : -5));
          }}
          className={`absolute inset-0 transition-colors duration-200 cursor-pointer ${
            !effectivePlaying && !audioOnly ? 'bg-black/45' : 'bg-transparent'
          }`}
        />

        {/* Hold-to-Boost 2x Indicator */}
        {boostActive && (
          <div
            className="pointer-events-none absolute top-4 left-1/2 z-20 -translate-x-1/2 rounded-full border bg-[#0b101ce0] px-4 py-1 text-xs font-extrabold text-white shadow-xl backdrop-blur-md"
            style={{ borderColor: 'var(--at-accent)' }}
          >
            2× Speed Boost
          </div>
        )}

        {/* Double-Click Edge Seek Ripple */}
        {seekRipple && (
          <div
            className={`pointer-events-none absolute top-1/2 z-20 -translate-y-1/2 rounded-full border border-white/25 bg-black/70 px-5 py-3 text-sm font-bold text-white backdrop-blur-md shadow-xl ${
              seekRipple.side === 'left' ? 'left-[14%]' : 'right-[14%]'
            }`}
          >
            {seekRipple.text}
          </div>
        )}

        {!effectivePlaying && !audioOnly && (
          <div
            aria-hidden="true"
            className="pointer-events-none absolute inset-x-0 top-0 h-20 bg-gradient-to-b from-black/95 via-black/75 to-transparent"
          />
        )}

        {/* Top-right frosted toast (SponsorBlock skip, Resume, A-B loop) */}
        {stageToast && (
          <div
            className="pointer-events-none absolute top-4 right-4 z-20 rounded-full border bg-[#0b101cd8] backdrop-blur-md px-4 py-1.5 text-xs font-bold text-white shadow-xl"
            style={{ borderColor: 'var(--at-accent)' }}
          >
            {stageToast}
          </div>
        )}

        {/* Auto-Play Up Next Countdown Glass Overlay */}
        {upNextCountdown > 0 && upNextTitle && (
          <div
            onClick={(e) => e.stopPropagation()}
            className="absolute left-1/2 top-1/2 z-20 w-[min(380px,90%)] -translate-x-1/2 -translate-y-1/2 rounded-2xl border bg-[#090d18e4] backdrop-blur-xl p-5 text-center space-y-3 shadow-2xl"
            style={{ borderColor: 'var(--at-accent)' }}
          >
            <div
              className="text-[11px] font-extrabold uppercase tracking-wider"
              style={{ color: 'var(--at-accent-text)' }}
            >
              Up Next in {upNextCountdown}s
            </div>
            <p className="text-sm font-bold text-white line-clamp-2">{upNextTitle}</p>
            <div className="flex items-center justify-center gap-2.5 pt-1">
              <button
                type="button"
                onClick={() => {
                  setUpNextCountdown(0);
                  if (explicitQueue.length > 0) onPlayNextInQueue();
                  else if (upNext[0]) onPlayRelated(upNext[0]);
                }}
                className="rounded-lg px-4 py-1.5 text-xs font-bold text-white cursor-pointer"
                style={{ backgroundColor: 'var(--at-accent)' }}
              >
                Play Now
              </button>
              <button
                type="button"
                onClick={() => setUpNextCountdown(0)}
                className="rounded-lg border border-white/15 bg-white/10 px-4 py-1.5 text-xs font-semibold text-white hover:bg-white/20 cursor-pointer"
              >
                Cancel
              </button>
            </div>
          </div>
        )}

        {/* Offline / Caption Size Banner when CC active in offline mode */}
        {settings.captionsEnabled && offlineMode && (
          <div
            className="pointer-events-none absolute left-1/2 -translate-x-1/2 rounded-lg border border-white/15 bg-[#06080ed4] backdrop-blur-md px-4 py-2 text-center font-semibold text-white"
            style={{
              bottom: hudVisible || !effectivePlaying ? '104px' : '24px',
              fontSize: `${settings.captionFontSize}px`,
            }}
          >
            Closed Captions enabled ({settings.captionFontSize}px)
          </div>
        )}

        {/* Center Play Button when paused */}
        {!effectivePlaying && upNextCountdown === 0 && (
          <button
            type="button"
            onClick={handleTogglePlay}
            aria-label="Play"
            className="absolute left-1/2 top-1/2 -translate-x-1/2 -translate-y-1/2 flex h-16 w-16 items-center justify-center rounded-full border border-white/25 bg-black/65 backdrop-blur-md text-white transition-transform hover:scale-105 cursor-pointer"
          >
            <Play className="h-7 w-7 fill-current ml-0.5" />
          </button>
        )}

        {/* Native Glass Transport HUD matching player_stage in video_player.slint */}
        <div
          onClick={(e) => e.stopPropagation()}
          className={`absolute bottom-3 left-3 right-3 glass-panel rounded-2xl p-3 space-y-2.5 transition-opacity duration-200 ${
            hudVisible || !effectivePlaying || audioOnly
              ? 'opacity-100'
              : 'opacity-0 pointer-events-none'
          }`}
        >
          {/* Scrubber with Hover Tooltip, SponsorBlock Overlays, A-B Loop Range & Chapters */}
          <div className="relative">
            {hoverScrubRatio !== null && hoverSecs !== null && (
              <div
                className="pointer-events-none absolute bottom-5 -translate-x-1/2 rounded-lg border border-white/25 bg-[#090d18eb] backdrop-blur-md px-2.5 py-1 text-center shadow-lg whitespace-nowrap"
                style={{ left: `${Math.min(94, Math.max(6, hoverScrubRatio * 100))}%` }}
              >
                <div className="font-mono text-[11px] font-bold text-white">
                  {formatClock(hoverSecs)}
                </div>
                {hoverChapter && (
                  <div className="text-[10px] text-slate-300 max-w-[180px] truncate">
                    {hoverChapter.title}
                  </div>
                )}
              </div>
            )}

            <div
              role="slider"
              aria-label="Seek"
              aria-valuemin={0}
              aria-valuemax={Math.floor(totalDuration)}
              aria-valuenow={Math.floor(effectiveTime)}
              tabIndex={0}
              onMouseMove={(e) => {
                const rect = e.currentTarget.getBoundingClientRect();
                setHoverScrubRatio(Math.min(1, Math.max(0, (e.clientX - rect.left) / rect.width)));
              }}
              onMouseLeave={() => setHoverScrubRatio(null)}
              onClick={(e) => {
                const rect = e.currentTarget.getBoundingClientRect();
                const ratio = Math.min(1, Math.max(0, (e.clientX - rect.left) / rect.width));
                handleSeekAbsolute(ratio * totalDuration);
              }}
              className="relative h-1.5 w-full cursor-pointer overflow-hidden rounded-full bg-white/20 hover:h-2 transition-all"
            >
              {/* Played bar */}
              <div
                className="h-full rounded-full"
                style={{ width: `${progressPct}%`, backgroundColor: 'var(--at-accent)' }}
              />

              {/* SponsorBlock color overlays */}
              {settings.sponsorblockEnabled &&
                sponsorSegments.map((seg, i) => {
                  const leftPct = Math.min(100, Math.max(0, (seg.startSecs / totalDuration) * 100));
                  const widthPct = Math.max(
                    0.8,
                    Math.min(100 - leftPct, ((seg.endSecs - seg.startSecs) / totalDuration) * 100)
                  );
                  return (
                    <span
                      key={`${seg.category}-${i}`}
                      style={{
                        left: `${leftPct}%`,
                        width: `${widthPct}%`,
                        backgroundColor: sponsorCategoryColor(seg.category),
                      }}
                      className="pointer-events-none absolute top-0 bottom-0 opacity-90"
                    />
                  );
                })}

              {/* A-B Loop range highlight */}
              {abStart !== null && abEnd !== null && abEnd > abStart && (
                <span
                  style={{
                    left: `${(abStart / totalDuration) * 100}%`,
                    width: `${((abEnd - abStart) / totalDuration) * 100}%`,
                  }}
                  className="pointer-events-none absolute top-0 bottom-0 bg-amber-400/75"
                />
              )}
              {abStart !== null && abEnd === null && (
                <span
                  style={{ left: `${(abStart / totalDuration) * 100}%` }}
                  className="pointer-events-none absolute top-0 bottom-0 w-1 bg-amber-400"
                />
              )}

              {/* Chapter tick notches */}
              {chapters.map((ch) => (
                <span
                  key={ch.startSecs}
                  style={{ left: `${(ch.startSecs / totalDuration) * 100}%` }}
                  className="pointer-events-none absolute top-0 bottom-0 w-0.5 bg-[#05070d]/85"
                />
              ))}
            </div>
          </div>

          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-1.5 min-w-0">
              <button
                type="button"
                onClick={handleTogglePlay}
                className="inline-flex items-center gap-1.5 rounded-lg px-3 py-1.5 text-xs font-bold text-white cursor-pointer"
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
                className="rounded-lg bg-white/10 px-2 py-1.5 text-[11px] font-semibold text-slate-200 hover:bg-white/20 cursor-pointer inline-flex items-center gap-1"
                title="Back 10s (J)"
              >
                <RotateCcw className="h-3 w-3" />
                <span>-10s</span>
              </button>
              <button
                type="button"
                onClick={() => handleSeekRelative(10)}
                className="rounded-lg bg-white/10 px-2 py-1.5 text-[11px] font-semibold text-slate-200 hover:bg-white/20 cursor-pointer inline-flex items-center gap-1"
                title="Forward 10s (L)"
              >
                <RotateCw className="h-3 w-3" />
                <span>+10s</span>
              </button>

              <span className="ml-1 font-mono text-xs tabular-nums text-slate-200 truncate max-w-[220px]">
                {formatClock(effectiveTime)} / {formatClock(totalDuration)}
                {activeChapter ? ` · ${activeChapter.title}` : ''}
              </span>
            </div>

            <div className="flex flex-wrap items-center gap-1.5">
              <button
                type="button"
                onClick={onToggleMute}
                className={`rounded-lg px-2 py-1.5 text-[11px] font-semibold cursor-pointer inline-flex items-center gap-1 ${
                  isMuted ? 'bg-rose-500/25 text-rose-300' : 'bg-white/10 text-slate-200 hover:bg-white/20'
                }`}
                title={isMuted ? 'Unmute (M)' : 'Mute (M)'}
              >
                {isMuted || volume === 0 ? (
                  <VolumeX className="h-3.5 w-3.5" />
                ) : (
                  <Volume2 className="h-3.5 w-3.5" />
                )}
                <span className="font-mono tabular-nums">
                  {isMuted ? 'Off' : `${volume}%`}
                </span>
              </button>

              <input
                type="range"
                min={0}
                max={100}
                value={isMuted ? 0 : volume}
                onChange={(e) => handleVolumeChange(Number(e.target.value))}
                aria-label="Volume"
                className="hidden sm:block w-14 accent-white cursor-pointer"
              />

              {/* Video Loop */}
              <button
                type="button"
                onClick={() => {
                  setLoopEnabled((v) => !v);
                  showStageToast(!loopEnabled ? 'Loop enabled' : 'Loop disabled');
                }}
                className={`rounded-lg border p-1.5 cursor-pointer ${
                  loopEnabled ? 'text-white' : 'border-transparent bg-white/10 text-slate-200 hover:bg-white/20'
                }`}
                style={
                  loopEnabled
                    ? { backgroundColor: 'var(--at-accent-soft)', borderColor: 'var(--at-accent)' }
                    : undefined
                }
                title="Loop Video"
              >
                <Repeat className="h-3.5 w-3.5" />
              </button>

              {/* A-B Loop */}
              <button
                type="button"
                onClick={handleCycleAbLoop}
                className={`rounded-lg border px-2 py-1 font-mono text-[11px] font-bold cursor-pointer ${
                  abStart !== null
                    ? 'border-amber-400 bg-amber-500/25 text-amber-300'
                    : 'border-transparent bg-white/10 text-slate-200 hover:bg-white/20'
                }`}
                title="A-B Segment Loop (Set A -> Set B -> Clear)"
              >
                {abLoopLabel}
              </button>

              {/* EQ Preset */}
              <button
                type="button"
                onClick={() => {
                  onCycleEqPreset();
                  const nextName = EQ_LABELS[(settings.eqPreset + 1) % EQ_LABELS.length];
                  showStageToast(`Audio EQ: ${nextName}`);
                }}
                className={`rounded-lg border px-2 py-1 text-[11px] font-bold cursor-pointer ${
                  eqLabel !== 'Flat'
                    ? 'text-white'
                    : 'border-transparent bg-white/10 text-slate-200 hover:bg-white/20'
                }`}
                style={
                  eqLabel !== 'Flat'
                    ? { backgroundColor: 'var(--at-accent-soft)', borderColor: 'var(--at-accent)' }
                    : undefined
                }
                title="Cycle 5-Band EQ Preset"
              >
                {eqLabel === 'Flat' ? 'EQ' : eqLabel}
              </button>

              {/* Playback Speed Cycle Pill */}
              <button
                type="button"
                onClick={handleCycleSpeed}
                className={`rounded-lg border px-2 py-1 font-mono text-[11px] font-bold cursor-pointer ${
                  playbackRate !== 1
                    ? 'text-white'
                    : 'border-transparent bg-white/10 text-slate-200 hover:bg-white/20'
                }`}
                style={
                  playbackRate !== 1
                    ? { backgroundColor: 'var(--at-accent-soft)', borderColor: 'var(--at-accent)' }
                    : undefined
                }
                title="Cycle Playback Speed"
              >
                {playbackRate}×
              </button>

              {/* Closed Captions (CC) */}
              <button
                type="button"
                onClick={() => onToggleCaptionsSetting(!settings.captionsEnabled)}
                className={`rounded-lg border px-2 py-1 text-[11px] font-bold cursor-pointer ${
                  settings.captionsEnabled
                    ? 'text-white'
                    : 'border-transparent bg-white/10 text-slate-200 hover:bg-white/20'
                }`}
                style={
                  settings.captionsEnabled
                    ? { backgroundColor: 'var(--at-accent-soft)', borderColor: 'var(--at-accent)' }
                    : undefined
                }
                title="Toggle Closed Captions (C)"
              >
                CC
              </button>

              {/* Theater Toggle inside HUD */}
              {!isFullscreen && (
                <button
                  type="button"
                  onClick={() => setTheaterMode((t) => !t)}
                  className={`hidden md:inline-flex rounded-lg border px-2.5 py-1 text-[11px] font-semibold cursor-pointer ${
                    theaterMode
                      ? 'text-white'
                      : 'border-transparent bg-white/10 text-slate-200 hover:bg-white/20'
                  }`}
                  style={
                    theaterMode
                      ? { backgroundColor: 'var(--at-accent-soft)', borderColor: 'var(--at-accent)' }
                      : undefined
                  }
                >
                  {theaterMode ? 'Default' : 'Theater'}
                </button>
              )}

              {activeFormat && (
                <span
                  className="hidden sm:inline font-mono text-[11px] font-bold px-1"
                  style={{ color: 'var(--at-accent-text)' }}
                >
                  {activeFormat.qualityLabel}
                </span>
              )}

              <button
                type="button"
                onClick={handleFullscreen}
                className="rounded-lg bg-white/10 px-2 py-1.5 text-slate-200 hover:bg-white/20 cursor-pointer inline-flex items-center gap-1 text-[11px] font-semibold"
                title="Fullscreen (F)"
              >
                <Maximize className="h-3.5 w-3.5" />
                {isFullscreen && <span>Exit Full</span>}
              </button>
            </div>
          </div>
        </div>
      </div>
    </div>
  );

  const detailsPaneEl = (
    <div className="space-y-4">
      {/* Title, Channel + Subscribe + Action Row */}
      <div className="space-y-3">
        <div className="flex flex-wrap items-center gap-2">
          <h1 className="font-display text-xl font-bold leading-snug text-white">
            {displayedTitle}
          </h1>
          {settings.dearrowEnabled && dearrowTitle && (
            <span
              className="rounded-md border px-2 py-0.5 text-[10px] font-bold text-white"
              style={{ backgroundColor: 'var(--at-accent-soft)', borderColor: 'var(--at-accent)' }}
            >
              DeArrow Clean Title
            </span>
          )}
        </div>

        <div className="flex flex-wrap items-center gap-2.5 text-xs text-slate-400">
          {video.channel && (
            <>
              <button
                type="button"
                onClick={() => onOpenChannel(video.channel)}
                className="rounded-full border border-white/10 bg-white/10 px-3.5 py-1.5 font-bold text-white hover:bg-white/20 transition-colors cursor-pointer"
              >
                {video.channel}
              </button>

              <button
                type="button"
                onClick={() => onToggleSubscribe({ id: '', name: video.channel })}
                className={`inline-flex items-center gap-1.5 rounded-full border px-4 py-1.5 text-xs font-bold text-white transition-all cursor-pointer ${
                  subscribed
                    ? 'border-white/25 bg-white/10 hover:bg-white/15'
                    : 'border-transparent hover:brightness-110'
                }`}
                style={!subscribed ? { backgroundColor: 'var(--at-accent)' } : undefined}
              >
                {subscribed ? <Check className="h-3.5 w-3.5" /> : <Plus className="h-3.5 w-3.5" />}
                <span>{subscribed ? 'Subscribed' : 'Subscribe'}</span>
              </button>
            </>
          )}

          {video.views && <span className="tabular-nums">{video.views}</span>}
          {video.publishedText && (
            <>
              <span aria-hidden="true">·</span>
              <span>{video.publishedText}</span>
            </>
          )}
        </div>

        <div className="flex flex-wrap items-center gap-2.5 pt-1">
          {/* Like / Dislike Pill + Ratio Bar */}
          <div className="flex flex-col gap-1">
            <div className="glass-panel inline-flex items-center overflow-hidden rounded-xl border border-white/15">
              <button
                type="button"
                onClick={() => setUserVote((v) => (v === 1 ? 0 : 1))}
                className={`inline-flex items-center gap-1.5 px-3.5 py-2 text-xs font-semibold transition-colors cursor-pointer ${
                  userVote === 1 ? 'text-white' : 'text-slate-200 hover:bg-white/10 hover:text-white'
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
                style={{ width: `${likeRatioPct}%`, backgroundColor: 'var(--at-accent)' }}
              />
            </div>
          </div>

          {!offlineMode && (
            <div className="glass-panel inline-flex items-center gap-1.5 rounded-xl px-2.5 py-2">
              <Languages className="h-3.5 w-3.5 text-slate-400 shrink-0" />
              <select
                aria-label="Captions and player language"
                value={selectedLang}
                onChange={(e) => {
                  const next = e.target.value;
                  setEmbedStartSec(Math.floor(ytTime));
                  setSelectedLang(next);
                  onToggleCaptionsSetting(next !== 'off');
                }}
                className="bg-transparent text-xs text-white focus:outline-none cursor-pointer max-w-[155px]"
              >
                <option value="off" className="bg-slate-900">
                  Captions: Off
                </option>
                {(captionTracks.length > 0 ? captionTracks : FALLBACK_PLAYER_LANGUAGES).map(
                  (track, idx) => (
                    <option key={`${track.code}-${idx}`} value={track.code} className="bg-slate-900">
                      {track.label}
                    </option>
                  )
                )}
              </select>
            </div>
          )}

          <button
            type="button"
            onClick={() => onAddToPlaylist(video)}
            className="glass-panel inline-flex items-center gap-1.5 rounded-xl px-3.5 py-2 text-xs font-semibold text-slate-100 hover:bg-white/15 cursor-pointer"
          >
            <Bookmark className="h-3.5 w-3.5" />
            <span>Playlist</span>
          </button>

          <HoldSlideDownloadButton
            video={video}
            onSelectQuality={onDownload}
            variant="button"
            label="Download"
            className="glass-panel font-semibold text-slate-100"
          />
        </div>
      </div>

      {/* Expandable Description & Clickable Chapters Card */}
      {(description || chapters.length > 0) && (
        <section className="glass-panel rounded-2xl p-4 space-y-3">
          <div className="flex items-center justify-between gap-2">
            <h2 className="text-sm font-bold text-white">
              {chapters.length > 0 ? 'Description & Chapters' : 'Description'}
            </h2>
            {description && (
              <button
                type="button"
                onClick={() => setDescriptionExpanded((v) => !v)}
                className="inline-flex items-center gap-1 rounded-md bg-white/10 px-2.5 py-1 text-[11px] font-bold hover:bg-white/15 cursor-pointer"
                style={{ color: 'var(--at-accent-text)' }}
              >
                <span>{descriptionExpanded ? 'Show less' : 'Show more'}</span>
                {descriptionExpanded ? (
                  <ChevronUp className="h-3.5 w-3.5" />
                ) : (
                  <ChevronDown className="h-3.5 w-3.5" />
                )}
              </button>
            )}
          </div>

          {chapters.length > 0 && (
            <div className="grid grid-cols-1 gap-1.5 sm:grid-cols-2">
              {chapters.map((ch) => {
                const isActive = activeChapter?.startSecs === ch.startSecs;
                return (
                  <button
                    key={ch.startSecs}
                    type="button"
                    onClick={() => handleSeekAbsolute(ch.startSecs)}
                    className={`flex items-center gap-2.5 rounded-lg border px-3 py-1.5 text-left transition-colors cursor-pointer ${
                      isActive
                        ? 'text-white'
                        : 'border-white/10 bg-white/[0.04] text-slate-200 hover:bg-white/10'
                    }`}
                    style={
                      isActive
                        ? {
                            backgroundColor: 'var(--at-accent-soft)',
                            borderColor: 'var(--at-accent)',
                          }
                        : undefined
                    }
                  >
                    <span
                      className="font-mono text-xs font-bold tabular-nums shrink-0"
                      style={{ color: 'var(--at-accent-text)' }}
                    >
                      {ch.timeText}
                    </span>
                    <span className="truncate text-xs font-medium">{ch.title}</span>
                  </button>
                );
              })}
            </div>
          )}

          {description && (
            <p
              className={`whitespace-pre-line text-xs leading-relaxed text-slate-300 ${
                descriptionExpanded ? '' : 'line-clamp-3'
              }`}
            >
              {description}
            </p>
          )}
        </section>
      )}

      {/* Timestamped Note Bookmarks Card */}
      {settings.timestampNotesEnabled && (
        <section className="glass-panel rounded-2xl p-4 space-y-3">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-2 text-sm font-bold text-white">
              <StickyNote className="h-4 w-4" style={{ color: 'var(--at-accent-text)' }} />
              <span>Timestamped Notes ({notes.length})</span>
            </div>
            <span className="font-mono text-[11px] tabular-nums text-slate-400">
              Current: {formatClock(effectiveTime)}
            </span>
          </div>

          <form
            onSubmit={(e) => {
              e.preventDefault();
              onAddNote(video.id, Math.floor(effectiveTime), noteInput.trim());
              setNoteInput('');
              showStageToast(`Bookmarked ${formatClock(effectiveTime)}`);
            }}
            className="flex items-center gap-2"
          >
            <input
              type="text"
              value={noteInput}
              onChange={(e) => setNoteInput(e.target.value)}
              placeholder={`Add a note at ${formatClock(effectiveTime)} (optional label)…`}
              className="glass-panel flex-1 rounded-xl px-3 py-2 text-xs text-white placeholder:text-slate-400 focus:border-white/30 focus:outline-none"
            />
            <button
              type="submit"
              className="inline-flex shrink-0 items-center gap-1.5 rounded-xl px-3.5 py-2 text-xs font-bold text-white cursor-pointer"
              style={{ backgroundColor: 'var(--at-accent)' }}
            >
              <BookmarkPlus className="h-3.5 w-3.5" />
              <span>Bookmark</span>
            </button>
          </form>

          {notes.length > 0 && (
            <div className="space-y-1.5">
              {notes
                .slice()
                .sort((a, b) => a.seconds - b.seconds)
                .map((note) => (
                  <div
                    key={note.id}
                    className="flex items-center justify-between gap-2 rounded-lg border border-white/10 bg-white/[0.04] px-3 py-2 hover:bg-white/10"
                  >
                    <button
                      type="button"
                      onClick={() => handleSeekAbsolute(note.seconds)}
                      className="flex min-w-0 flex-1 items-center gap-2.5 text-left cursor-pointer"
                    >
                      <span
                        className="shrink-0 font-mono text-xs font-bold tabular-nums"
                        style={{ color: 'var(--at-accent-text)' }}
                      >
                        {formatClock(note.seconds)}
                      </span>
                      <span className="truncate text-xs text-slate-200">
                        {note.label || 'Saved moment'}
                      </span>
                    </button>
                    <button
                      type="button"
                      onClick={() => onDeleteNote(note.id)}
                      className="rounded-md p-1 text-slate-400 hover:bg-rose-500/20 hover:text-rose-300 cursor-pointer shrink-0"
                      aria-label="Delete note"
                    >
                      <Trash2 className="h-3.5 w-3.5" />
                    </button>
                  </div>
                ))}
            </div>
          )}
        </section>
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
            <p className="text-xs text-slate-400">No comments loaded for this video.</p>
          ) : (
            <div className="space-y-3">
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
  );

  const sidebarEl = (
    <aside className="space-y-4">
      {/* Stream Quality & Audio Language Card */}
      <div className="glass-panel rounded-2xl p-4 space-y-2.5">
        <div className="flex items-center justify-between text-xs">
          <span className="font-bold text-white">Stream Quality</span>
          <span className="font-mono font-bold" style={{ color: 'var(--at-accent-text)' }}>
            {activeFormat ? activeFormat.qualityLabel : 'Auto HD'}
          </span>
        </div>

        {formats.length > 0 && (
          <div className="space-y-1.5">
            {formats.slice(0, 6).map((fmt) => {
              const selected = fmt.itag === activeFormat?.itag;
              return (
                <button
                  key={fmt.itag}
                  type="button"
                  onClick={() => setSelectedItag(fmt.itag)}
                  className={`flex w-full items-center justify-between gap-2 rounded-lg border px-2.5 py-1.5 text-left text-xs transition-colors cursor-pointer ${
                    selected
                      ? 'text-white'
                      : 'border-transparent bg-white/[0.04] text-slate-200 hover:bg-white/10'
                  }`}
                  style={
                    selected
                      ? { backgroundColor: 'var(--at-accent-soft)', borderColor: 'var(--at-accent)' }
                      : undefined
                  }
                >
                  <span className="truncate font-medium">
                    {fmt.qualityLabel} · {fmt.codecs || fmt.mimeType}
                  </span>
                  <span className="shrink-0 font-mono text-[11px] text-slate-400">
                    {Math.round((fmt.bitrate || 0) / 1000)} kbps
                  </span>
                </button>
              );
            })}
          </div>
        )}

        <div className="pt-2 border-t border-white/10 space-y-1.5">
          <div className="text-xs font-bold text-white">
            Audio Language · {audioOptions[selectedAudioIdx]?.label ?? 'Original'}
          </div>
          {audioOptions.map((trk, idx) => (
            <button
              key={`${trk.label}-${idx}`}
              type="button"
              onClick={() => setSelectedAudioIdx(idx)}
              className={`flex w-full items-center justify-between rounded-lg px-2.5 py-1.5 text-xs cursor-pointer ${
                selectedAudioIdx === idx
                  ? 'text-white'
                  : 'bg-white/[0.04] text-slate-300 hover:bg-white/10'
              }`}
              style={
                selectedAudioIdx === idx
                  ? { backgroundColor: 'var(--at-accent-soft)' }
                  : undefined
              }
            >
              <span>{trk.label}</span>
              <span className="font-mono text-[11px] text-slate-400">{trk.lang}</span>
            </button>
          ))}
        </div>
      </div>

      {/* Active Playback Queue Card */}
      {explicitQueue.length > 0 && (
        <div
          className="glass-panel rounded-2xl border p-4 space-y-2.5"
          style={{ borderColor: 'var(--at-accent)' }}
        >
          <div className="flex items-center justify-between gap-2">
            <span className="text-xs font-bold text-white">
              Queue ({explicitQueue.length})
            </span>
            <div className="flex items-center gap-1.5">
              <button
                type="button"
                onClick={onPlayNextInQueue}
                className="rounded-md px-2.5 py-1 text-[10px] font-bold text-white cursor-pointer"
                style={{ backgroundColor: 'var(--at-accent)' }}
              >
                Play Next
              </button>
              <button
                type="button"
                onClick={onClearQueue}
                className="rounded-md bg-white/10 px-2 py-1 text-[10px] font-semibold text-slate-300 hover:bg-white/20 cursor-pointer"
              >
                Clear
              </button>
            </div>
          </div>

          <div className="space-y-1.5">
            {explicitQueue.map((qi, qIdx) => (
              <div
                key={`${qi.id}-${qIdx}`}
                className="flex items-center justify-between gap-2 rounded-lg bg-white/[0.05] px-2.5 py-1.5 hover:bg-white/10"
              >
                <button
                  type="button"
                  onClick={() => onPlayRelated(qi)}
                  className="min-w-0 flex-1 text-left cursor-pointer"
                >
                  <div className="truncate text-xs font-semibold text-white">
                    {qIdx + 1}. {qi.title}
                  </div>
                  <div className="truncate text-[10px] text-slate-400">
                    {qi.channel}
                    {qi.duration ? ` · ${qi.duration}` : ''}
                  </div>
                </button>
                <button
                  type="button"
                  onClick={() => onRemoveFromQueue(qIdx)}
                  className="rounded-md bg-white/10 p-1 text-slate-300 hover:bg-rose-500/40 hover:text-white cursor-pointer shrink-0"
                  title="Remove from queue"
                >
                  <X className="h-3 w-3" />
                </button>
              </div>
            ))}
          </div>
        </div>
      )}

      {/* Up Next Related Videos */}
      {upNext.length > 0 && (
        <div className="glass-panel rounded-2xl p-4 space-y-2.5">
          <h2 className="text-sm font-bold text-white">Up Next</h2>
          <div className="space-y-2">
            {upNext.map((item) => (
              <div
                key={item.id}
                className="flex w-full items-center gap-2.5 rounded-xl bg-white/[0.04] p-1.5 hover:bg-white/10 transition-colors"
              >
                <button
                  type="button"
                  onClick={() => onPlayRelated(item)}
                  className="relative shrink-0 cursor-pointer"
                >
                  <img
                    src={item.thumbnailUrl}
                    alt={item.title}
                    referrerPolicy="no-referrer"
                    className="h-16 w-28 rounded-lg object-cover bg-slate-950"
                  />
                  {item.duration && (
                    <span className="absolute bottom-1 right-1 rounded bg-black/85 px-1 py-0.5 font-mono text-[10px] font-semibold text-white">
                      {item.duration}
                    </span>
                  )}
                </button>

                <div className="min-w-0 flex-1 space-y-1">
                  <button
                    type="button"
                    onClick={() => onPlayRelated(item)}
                    className="block text-left text-xs font-semibold text-slate-100 hover:text-white line-clamp-2 cursor-pointer"
                  >
                    {item.title}
                  </button>
                  <div className="flex items-center justify-between gap-1.5">
                    {item.channel ? (
                      <button
                        type="button"
                        onClick={() => onOpenChannel(item.channel)}
                        className="truncate text-[11px] text-slate-400 hover:text-white hover:underline cursor-pointer"
                      >
                        {item.channel}
                      </button>
                    ) : (
                      <span />
                    )}
                    <button
                      type="button"
                      onClick={() => onAddToQueue(item)}
                      className="shrink-0 rounded-md border border-white/10 bg-white/10 p-1 text-slate-200 hover:bg-white/20 hover:text-white cursor-pointer"
                      title="Add to Queue"
                    >
                      <ListPlus className="h-3 w-3" />
                    </button>
                  </div>
                </div>
              </div>
            ))}
          </div>
        </div>
      )}
    </aside>
  );

  return (
    <div className="space-y-4 pb-10">
      {/* Top Navigation & Mode Bar matching video_player.slint */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <button
          type="button"
          onClick={onClose}
          className="glass-panel inline-flex items-center gap-2 rounded-xl px-4 py-2 text-xs font-semibold text-slate-200 hover:text-white hover:bg-white/10 transition-colors cursor-pointer"
        >
          <ArrowLeft className="h-4 w-4" />
          <span>Back</span>
        </button>

        <div className="flex flex-wrap items-center gap-2">
          <button
            type="button"
            onClick={onCycleSleepTimer}
            className={`glass-panel inline-flex items-center gap-1.5 rounded-xl border px-3.5 py-2 text-xs font-semibold transition-colors cursor-pointer ${
              sleepTimerLabel ? 'text-white' : 'text-slate-200 hover:bg-white/10 hover:text-white'
            }`}
            style={
              sleepTimerLabel
                ? { backgroundColor: 'var(--at-accent-soft)', borderColor: 'var(--at-accent)' }
                : undefined
            }
          >
            <Moon className="h-3.5 w-3.5" />
            <span>{sleepTimerLabel || 'Sleep'}</span>
          </button>

          <button
            type="button"
            onClick={() => setAudioOnly((v) => !v)}
            className={`glass-panel inline-flex items-center gap-1.5 rounded-xl border px-3.5 py-2 text-xs font-semibold transition-colors cursor-pointer ${
              audioOnly ? 'text-white' : 'text-slate-200 hover:bg-white/10 hover:text-white'
            }`}
            style={
              audioOnly
                ? { backgroundColor: 'var(--at-accent-soft)', borderColor: 'var(--at-accent)' }
                : undefined
            }
          >
            <Headphones className="h-3.5 w-3.5" />
            <span>{audioOnly ? 'Audio On' : 'Audio Only'}</span>
          </button>

          <button
            type="button"
            onClick={() => setTheaterMode((t) => !t)}
            className={`glass-panel inline-flex items-center gap-1.5 rounded-xl border px-3.5 py-2 text-xs font-semibold transition-colors cursor-pointer ${
              theaterMode ? 'text-white' : 'text-slate-200 hover:bg-white/10 hover:text-white'
            }`}
            style={
              theaterMode
                ? { backgroundColor: 'var(--at-accent-soft)', borderColor: 'var(--at-accent)' }
                : undefined
            }
          >
            <Maximize2 className="h-3.5 w-3.5" />
            <span>{theaterMode ? 'Default' : 'Theater'}</span>
          </button>

          <button
            type="button"
            onClick={handleFullscreen}
            className={`glass-panel inline-flex items-center gap-1.5 rounded-xl border px-3.5 py-2 text-xs font-semibold transition-colors cursor-pointer ${
              isFullscreen ? 'text-white' : 'text-slate-200 hover:bg-white/10 hover:text-white'
            }`}
            style={
              isFullscreen
                ? { backgroundColor: 'var(--at-accent-soft)', borderColor: 'var(--at-accent)' }
                : undefined
            }
          >
            <Maximize className="h-3.5 w-3.5" />
            <span>Fullscreen</span>
          </button>

          <button
            type="button"
            onClick={onDetachPip}
            className="inline-flex items-center gap-1.5 rounded-xl px-4 py-2 text-xs font-bold text-white transition-opacity hover:opacity-90 cursor-pointer"
            style={{ backgroundColor: 'var(--at-accent)' }}
          >
            <PictureInPicture2 className="h-3.5 w-3.5" />
            <span>PiP</span>
          </button>
        </div>
      </div>

      {theaterMode ? (
        <div className="space-y-6">
          {playerStageEl}
          <div className="grid grid-cols-1 gap-6 xl:grid-cols-[minmax(0,1fr)_368px]">
            {detailsPaneEl}
            {sidebarEl}
          </div>
        </div>
      ) : (
        <div className="grid grid-cols-1 gap-6 xl:grid-cols-[minmax(0,1fr)_368px]">
          <div className="space-y-5">
            {playerStageEl}
            {detailsPaneEl}
          </div>
          {sidebarEl}
        </div>
      )}
    </div>
  );
}
