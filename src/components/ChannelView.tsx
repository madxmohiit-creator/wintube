import { useEffect, useState } from 'react';
import { ArrowLeft, Download, Plus, RefreshCw, Tv } from 'lucide-react';
import type { ChannelProfile, VideoItem } from '../types';

interface ChannelViewProps {
  channelQuery: string;
  onBack: () => void;
  onPlayVideo: (video: VideoItem, queue: VideoItem[]) => void;
  onDownloadVideo: (video: VideoItem) => void;
  onAddToPlaylist: (video: VideoItem) => void;
}

export function ChannelView({
  channelQuery,
  onBack,
  onPlayVideo,
  onDownloadVideo,
  onAddToPlaylist,
}: ChannelViewProps) {
  const [profile, setProfile] = useState<ChannelProfile | null>(null);
  const [videos, setVideos] = useState<VideoItem[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [reloadNonce, setReloadNonce] = useState(0);

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setError(null);

    fetch(`/api/innertube/channel?q=${encodeURIComponent(channelQuery)}`)
      .then(async (res) => {
        const data = await res.json();
        if (!res.ok) throw new Error(data.error || 'Could not load channel.');
        return data as { profile: ChannelProfile; videos: VideoItem[] };
      })
      .then((data) => {
        if (cancelled) return;
        setProfile(data.profile);
        setVideos(Array.isArray(data.videos) ? data.videos : []);
      })
      .catch((err) => {
        if (cancelled) return;
        setError(err instanceof Error ? err.message : 'Unable to load channel.');
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });

    return () => {
      cancelled = true;
    };
  }, [channelQuery, reloadNonce]);

  return (
    <div className="space-y-6 pb-8">
      <div className="flex items-center justify-between gap-3">
        <button
          type="button"
          onClick={onBack}
          className="glass-panel inline-flex items-center gap-2 rounded-xl px-4 py-2 text-xs font-semibold text-slate-200 hover:text-white hover:bg-white/10 transition-colors cursor-pointer"
        >
          <ArrowLeft className="h-4 w-4" />
          <span>Back</span>
        </button>

        <button
          type="button"
          onClick={() => setReloadNonce((n) => n + 1)}
          className="glass-panel inline-flex items-center gap-2 rounded-xl px-3.5 py-2 text-xs font-medium text-slate-300 hover:text-white hover:bg-white/10 transition-colors cursor-pointer"
          title="Refresh channel uploads"
        >
          <RefreshCw className={`h-3.5 w-3.5 ${loading ? 'animate-spin' : ''}`} />
          <span>Refresh</span>
        </button>
      </div>

      {/* Native In-App Channel Header Card */}
      <section className="glass-panel overflow-hidden rounded-3xl">
        <div className="relative h-36 sm:h-48 w-full bg-slate-950 overflow-hidden">
          {profile?.bannerUrl ? (
            <img
              src={profile.bannerUrl}
              alt={`${profile.name} banner`}
              referrerPolicy="no-referrer"
              className="h-full w-full object-cover"
            />
          ) : (
            <div
              className="h-full w-full opacity-40"
              style={{
                background:
                  'radial-gradient(circle at 20% 40%, var(--at-accent), transparent 65%)',
              }}
            />
          )}
          <div className="absolute inset-0 bg-gradient-to-t from-black/80 via-black/25 to-transparent" />
        </div>

        <div className="relative px-6 pb-6">
          <div className="-mt-10 sm:-mt-12 flex flex-col gap-4 sm:flex-row sm:items-end">
            <div className="h-20 w-20 sm:h-24 sm:w-24 shrink-0 overflow-hidden rounded-full border-2 border-white/25 bg-slate-900 shadow-xl flex items-center justify-center">
              {profile?.avatarUrl ? (
                <img
                  src={profile.avatarUrl}
                  alt={profile.name}
                  referrerPolicy="no-referrer"
                  className="h-full w-full object-cover"
                />
              ) : (
                <Tv className="h-8 w-8 text-slate-400" />
              )}
            </div>

            <div className="min-w-0 flex-1 space-y-1 pt-1">
              <h1 className="font-display text-2xl font-bold tracking-tight text-white truncate">
                {profile?.name || channelQuery}
              </h1>
              <div className="flex flex-wrap items-center gap-2 text-xs text-slate-300">
                {profile?.handle && <span className="font-mono text-slate-200">{profile.handle}</span>}
                {profile?.handle && profile?.subscribers && <span aria-hidden="true">·</span>}
                {profile?.subscribers && <span>{profile.subscribers}</span>}
                {videos.length > 0 && (
                  <>
                    <span aria-hidden="true">·</span>
                    <span className="tabular-nums text-slate-400">{videos.length} uploads loaded</span>
                  </>
                )}
              </div>
            </div>
          </div>

          {profile?.description && (
            <p className="mt-4 max-w-3xl text-xs leading-relaxed text-slate-300 line-clamp-3">
              {profile.description}
            </p>
          )}
        </div>
      </section>

      {error && (
        <div className="glass-panel rounded-2xl px-4 py-3 text-xs text-rose-300">{error}</div>
      )}

      {/* Channel Uploads Grid */}
      {loading && videos.length === 0 ? (
        <div className="grid grid-cols-[repeat(auto-fill,minmax(285px,1fr))] gap-5">
          {Array.from({ length: 8 }).map((_, i) => (
            <div key={i} className="glass-panel overflow-hidden rounded-2xl animate-pulse">
              <div className="aspect-video bg-white/5" />
              <div className="space-y-2.5 p-3.5">
                <div className="h-4 w-5/6 rounded bg-white/10" />
                <div className="h-3 w-1/2 rounded bg-white/5" />
              </div>
            </div>
          ))}
        </div>
      ) : videos.length === 0 ? (
        <div className="glass-panel flex flex-col items-center justify-center rounded-2xl px-6 py-16 text-center">
          <p className="font-display text-sm font-semibold text-white">No uploads found for this channel</p>
          <p className="mt-1 text-xs text-slate-400">Try refreshing to reload channel videos.</p>
        </div>
      ) : (
        <div className="grid grid-cols-[repeat(auto-fill,minmax(285px,1fr))] gap-5">
          {videos.map((video) => (
            <article
              key={video.id}
              className="group glass-panel flex flex-col overflow-hidden rounded-2xl transition-transform duration-150 hover:-translate-y-0.5"
            >
              <button
                type="button"
                onClick={() => onPlayVideo(video, videos)}
                className="relative aspect-video w-full overflow-hidden bg-slate-950 text-left cursor-pointer"
              >
                <img
                  src={video.thumbnailUrl}
                  alt={video.title}
                  referrerPolicy="no-referrer"
                  loading="lazy"
                  className="h-full w-full object-cover transition-transform duration-300 group-hover:scale-[1.03]"
                />
                {video.duration && (
                  <span className="absolute bottom-2 right-2 rounded-md bg-black/80 px-1.5 py-0.5 font-mono text-[11px] tabular-nums text-white">
                    {video.duration}
                  </span>
                )}
              </button>

              <div className="flex flex-1 flex-col justify-between gap-2.5 p-3.5">
                <button
                  type="button"
                  onClick={() => onPlayVideo(video, videos)}
                  className="block text-left font-display text-sm font-semibold leading-snug text-slate-100 hover:text-white line-clamp-2 cursor-pointer"
                >
                  {video.title}
                </button>

                <div className="flex items-center justify-between gap-2">
                  <div className="min-w-0 text-xs text-slate-400 truncate">
                    {video.views && <span className="tabular-nums">{video.views}</span>}
                    {video.views && video.publishedText && <span aria-hidden="true"> · </span>}
                    {video.publishedText && <span>{video.publishedText}</span>}
                  </div>

                  <div className="flex items-center gap-1 shrink-0">
                    <button
                      type="button"
                      onClick={() => onAddToPlaylist(video)}
                      className="rounded-lg bg-white/5 p-1.5 text-slate-300 hover:bg-white/15 hover:text-white cursor-pointer"
                      title="Add to playlist"
                    >
                      <Plus className="h-3.5 w-3.5" />
                    </button>
                    <button
                      type="button"
                      onClick={() => onDownloadVideo(video)}
                      className="rounded-lg bg-white/5 p-1.5 text-slate-300 hover:bg-white/15 hover:text-white cursor-pointer"
                      title="Download"
                    >
                      <Download className="h-3.5 w-3.5" />
                    </button>
                  </div>
                </div>
              </div>
            </article>
          ))}
        </div>
      )}
    </div>
  );
}
