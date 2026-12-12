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
}
