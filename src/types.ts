export type AppView = 'home' | 'search' | 'playlists' | 'downloads' | 'settings';

export type ThemePresetId =
  | 'obsidian-crimson'
  | 'mica-cyan'
  | 'oled-violet'
  | 'charcoal-amber';

export interface ThemePreset {
  id: ThemePresetId;
  name: string;
  subtitle: string;
  windowsEffect: 'Acrylic Dark' | 'Windows 11 Mica' | 'OLED Mica Alt' | 'Warm Acrylic';
  bg: string;
  surfaceSolid: string;
  surfaceElevated: string;
  accent: string;
  accentSoft: string;
  accentText: string;
  border: string;
  slintBgHex: string;
  slintSurfaceHex: string;
  slintAccentHex: string;
}

export interface ThemeConfig {
  presetId: ThemePresetId;
  glassOpacity: number;
  blurRadius: number;
  vibrancyMode: 'mica' | 'acrylic' | 'solid';
}

export interface AppSettings {
  ambientMode: boolean;
  sponsorblockEnabled: boolean;
  sbSponsor: boolean;
  sbIntro: boolean;
  sbOutro: boolean;
  sbSelfpromo: boolean;
  sbInteraction: boolean;
  dearrowEnabled: boolean;
  eqPreset: number; // 0: Flat, 1: Bass Boost, 2: Vocal, 3: Cinema, 4: Night
  loudnessNorm: boolean;
  resumePlayback: boolean;
  autoplayUpNext: boolean;
  captionsEnabled: boolean;
  captionFontSize: 14 | 18 | 24;
  minimizeToTray: boolean;
  historyEnabled: boolean;
  dockWidth: number;
  dockHeight: number;
  downloadDir: string;
}

export const DEFAULT_APP_SETTINGS: AppSettings = {
  ambientMode: true,
  sponsorblockEnabled: true,
  sbSponsor: true,
  sbIntro: true,
  sbOutro: true,
  sbSelfpromo: true,
  sbInteraction: true,
  dearrowEnabled: false,
  eqPreset: 0,
  loudnessNorm: false,
  resumePlayback: true,
  autoplayUpNext: true,
  captionsEnabled: false,
  captionFontSize: 18,
  minimizeToTray: false,
  historyEnabled: true,
  dockWidth: 632,
  dockHeight: 58,
  downloadDir: 'C:\\Users\\You\\Videos\\WinTube',
};

export interface SponsorSegment {
  category: string;
  startSecs: number;
  endSecs: number;
}

export interface VideoChapter {
  title: string;
  startSecs: number;
  timeText: string;
}

export interface StreamFormat {
  itag: number;
  qualityLabel: string;
  mimeType: string;
  codecs: string;
  bitrate: number;
  fps?: number;
  contentLength?: number;
  url?: string;
}

export type SearchFilter = 'relevance' | 'latest' | 'channels' | 'shorts';

export interface CaptionTrackOption {
  code: string;
  label: string;
  isAuto: boolean;
}

export interface SearchChannelItem {
  id: string;
  name: string;
  handle: string;
  subscribers: string;
  description: string;
  avatarUrl: string;
}

export interface VideoItem {
  id: string;
  title: string;
  channel: string;
  duration: string;
  durationSeconds: number;
  views: string;
  publishedText: string;
  thumbnailUrl: string;
  description: string;
  isShort?: boolean;
}

export interface ChannelProfile {
  id: string;
  name: string;
  handle: string;
  subscribers: string;
  description: string;
  avatarUrl: string;
  bannerUrl: string;
}

export interface ChannelSubscription {
  key: string;
  id: string;
  name: string;
  handle?: string;
  subscribers?: string;
  avatarUrl?: string;
  subscribedAt: number;
}

export interface VideoComment {
  id: string;
  author: string;
  avatarUrl: string;
  published: string;
  text: string;
  likes: string;
}

export interface VideoEngagement {
  likes: number;
  dislikes: number;
  likeText: string;
  dislikeText: string;
  likeRatio: number;
  commentCountText: string;
  comments: VideoComment[];
}

export interface Playlist {
  id: string;
  name: string;
  description: string;
  createdAt: string;
  videoIds: string[];
}

export type DownloadStatus = 'queued' | 'downloading' | 'paused' | 'completed' | 'failed';

export interface DownloadTask {
  id: string;
  video: VideoItem;
  quality: string;
  format: 'MP4' | 'OPUS';
  status: DownloadStatus;
  progress: number;
  totalMb: number;
  downloadedMb: number;
  speedMbps: number;
  savedPath: string;
  createdAt: string;
}

export interface WatchHistoryEntry {
  videoId: string;
  title: string;
  channel: string;
  watchCount: number;
  lastWatchedAt: number;
  resumeSecs?: number;
  video?: VideoItem;
}
