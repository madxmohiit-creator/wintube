import { Check, Database, RotateCcw, Sliders, Sparkles, Trash2 } from 'lucide-react';
import { THEME_PRESETS } from '../data/themes';
import type { ThemeConfig } from '../types';

interface SettingsViewProps {
  config: ThemeConfig;
  onChangeTheme: (next: ThemeConfig) => void;
  ambientMode: boolean;
  onToggleAmbientMode: () => void;
  watchedCount: number;
  onResetAlgorithmCache: () => void;
  onClearMediaCache: () => void;
  statusMessage: string | null;
}

export function SettingsView({
  config,
  onChangeTheme,
  ambientMode,
  onToggleAmbientMode,
  watchedCount,
  onResetAlgorithmCache,
  onClearMediaCache,
  statusMessage,
}: SettingsViewProps) {
  return (
    <div className="space-y-6 pb-8 max-w-4xl">
      <div className="flex flex-wrap items-end justify-between gap-3">
        <div>
          <h1 className="font-display text-2xl font-bold tracking-tight text-white">Settings</h1>
          <p className="mt-1 text-sm text-slate-400">
            Playback ambiance, recommendation algorithm cache, and appearance themes.
          </p>
        </div>

        {statusMessage && (
          <div className="glass-panel rounded-xl px-3.5 py-1.5 text-xs font-medium text-emerald-300 border border-emerald-400/30">
            {statusMessage}
          </div>
        )}
      </div>

      {/* Playback & Ambient Mode */}
      <section className="glass-panel rounded-2xl p-6 space-y-4">
        <div className="flex items-center gap-2 font-display text-sm font-semibold text-white">
          <Sparkles className="h-4 w-4 text-slate-400" />
          <span>Playback &amp; Visuals</span>
        </div>

        <div className="flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between rounded-xl bg-white/[0.03] border border-white/10 p-4">
          <div className="space-y-1">
            <div className="text-sm font-semibold text-white">Ambient Mode</div>
            <p className="text-xs text-slate-400">
              Casts a soft, GPU-accelerated cinematic halo around the video player sampled from the active video.
            </p>
          </div>
          <button
            type="button"
            role="switch"
            aria-checked={ambientMode}
            onClick={onToggleAmbientMode}
            className={`relative inline-flex h-7 w-12 shrink-0 items-center rounded-full border transition-colors cursor-pointer ${
              ambientMode
                ? 'border-white/25'
                : 'bg-white/10 border-white/15'
            }`}
            style={ambientMode ? { backgroundColor: 'var(--at-accent)' } : undefined}
          >
            <span
              className={`inline-block h-5 w-5 transform rounded-full bg-white shadow transition-transform ${
                ambientMode ? 'translate-x-6' : 'translate-x-1'
              }`}
            />
          </button>
        </div>
      </section>

      {/* Algorithm & Cache Controls */}
      <section className="glass-panel rounded-2xl p-6 space-y-4">
        <div className="flex items-center gap-2 font-display text-sm font-semibold text-white">
          <Database className="h-4 w-4 text-slate-400" />
          <span>Algorithm &amp; Cache</span>
        </div>

        <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
          <div className="flex flex-col justify-between gap-4 rounded-xl bg-white/[0.03] border border-white/10 p-4">
            <div className="space-y-1">
              <div className="flex items-center justify-between gap-2">
                <span className="text-sm font-semibold text-white">Reset Algorithm Cache</span>
                <span className="font-mono text-[11px] tabular-nums text-slate-400">
                  {watchedCount} watched
                </span>
              </div>
              <p className="text-xs leading-relaxed text-slate-400">
                Clears local watch-history seeds and immediately resets Home recommendations back to YouTube&apos;s default feed.
              </p>
            </div>
            <button
              type="button"
              onClick={onResetAlgorithmCache}
              className="inline-flex items-center justify-center gap-2 rounded-xl px-4 py-2 text-xs font-semibold text-white transition-opacity hover:opacity-90 cursor-pointer"
              style={{ backgroundColor: 'var(--at-accent)' }}
            >
              <RotateCcw className="h-3.5 w-3.5" />
              <span>Reset Suggestions to Default</span>
            </button>
          </div>

          <div className="flex flex-col justify-between gap-4 rounded-xl bg-white/[0.03] border border-white/10 p-4">
            <div className="space-y-1">
              <div className="text-sm font-semibold text-white">Clear Media &amp; Feed Cache</div>
              <p className="text-xs leading-relaxed text-slate-400">
                Purges cached video metadata, thumbnails, and channel responses, then reloads fresh results from YouTube.
              </p>
            </div>
            <button
              type="button"
              onClick={onClearMediaCache}
              className="inline-flex items-center justify-center gap-2 rounded-xl border border-white/15 bg-white/5 px-4 py-2 text-xs font-semibold text-slate-100 hover:bg-white/10 transition-colors cursor-pointer"
            >
              <Trash2 className="h-3.5 w-3.5" />
              <span>Clear Cached Metadata</span>
            </button>
          </div>
        </div>
      </section>

      {/* Themes & Appearance (Moved inside Settings) */}
      <section className="space-y-4">
        <div>
          <h2 className="font-display text-base font-bold text-white">Themes &amp; Appearance</h2>
          <p className="mt-0.5 text-xs text-slate-400">
            Customize dark glass accents, translucency, and Windows backdrop material.
          </p>
        </div>

        <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
          {THEME_PRESETS.map((preset) => {
            const selected = config.presetId === preset.id;
            return (
              <button
                key={preset.id}
                type="button"
                onClick={() => onChangeTheme({ ...config, presetId: preset.id })}
                className={`glass-panel flex items-start justify-between gap-4 rounded-2xl p-5 text-left transition-all cursor-pointer ${
                  selected ? 'border-white/30 ring-1 ring-white/20' : 'hover:border-white/15'
                }`}
                style={selected ? { backgroundColor: preset.accentSoft } : undefined}
              >
                <div className="flex items-start gap-4">
                  <div
                    className="flex h-11 w-11 shrink-0 items-center justify-center rounded-xl border border-white/15"
                    style={{ backgroundColor: preset.bg }}
                  >
                    <span
                      className="h-5 w-5 rounded-md"
                      style={{ backgroundColor: preset.accent }}
                    />
                  </div>
                  <div className="space-y-1">
                    <div className="font-display text-sm font-semibold text-white">
                      {preset.name}
                    </div>
                    <p className="text-xs leading-relaxed text-slate-300">{preset.subtitle}</p>
                  </div>
                </div>

                {selected && (
                  <span className="flex h-6 w-6 shrink-0 items-center justify-center rounded-full bg-white/15 text-white">
                    <Check className="h-3.5 w-3.5" />
                  </span>
                )}
              </button>
            );
          })}
        </div>

        <div className="glass-panel rounded-2xl p-6 space-y-5">
          <div className="flex items-center gap-2 font-display text-sm font-semibold text-white">
            <Sliders className="h-4 w-4 text-slate-400" />
            <span>Glass &amp; Backdrop Tuning</span>
          </div>

          <div className="grid grid-cols-1 gap-6 sm:grid-cols-2">
            <div className="space-y-2">
              <div className="flex items-center justify-between text-xs">
                <span className="text-slate-300">Surface Opacity</span>
                <span className="font-mono tabular-nums text-white">
                  {Math.round(config.glassOpacity * 100)}%
                </span>
              </div>
              <input
                type="range"
                min={0.45}
                max={0.92}
                step={0.02}
                value={config.glassOpacity}
                onChange={(e) =>
                  onChangeTheme({ ...config, glassOpacity: parseFloat(e.target.value) })
                }
                className="w-full accent-white cursor-pointer"
              />
            </div>

            <div className="space-y-2">
              <div className="flex items-center justify-between text-xs">
                <span className="text-slate-300">Backdrop Blur</span>
                <span className="font-mono tabular-nums text-white">{config.blurRadius}px</span>
              </div>
              <input
                type="range"
                min={8}
                max={32}
                step={2}
                value={config.blurRadius}
                onChange={(e) =>
                  onChangeTheme({ ...config, blurRadius: parseInt(e.target.value, 10) })
                }
                className="w-full accent-white cursor-pointer"
              />
            </div>
          </div>

          <div className="grid grid-cols-3 gap-2 pt-1">
            {(
              [
                ['mica', 'Mica'],
                ['acrylic', 'Acrylic'],
                ['solid', 'Solid'],
              ] as const
            ).map(([mode, label]) => (
              <button
                key={mode}
                type="button"
                onClick={() => onChangeTheme({ ...config, vibrancyMode: mode })}
                className={`rounded-xl py-2 text-xs font-semibold transition-colors cursor-pointer ${
                  config.vibrancyMode === mode
                    ? 'text-white border border-white/20'
                    : 'bg-white/5 text-slate-400 hover:text-white'
                }`}
                style={
                  config.vibrancyMode === mode
                    ? { backgroundColor: 'var(--at-accent)' }
                    : undefined
                }
              >
                {label}
              </button>
            ))}
          </div>
        </div>
      </section>
    </div>
  );
}
