import { useRef, useState } from 'react';
import {
  Check,
  Database,
  Dock,
  FolderOpen,
  HardDriveDownload,
  Monitor,
  Palette,
  Play,
  Plus,
  RefreshCw,
  RotateCcw,
  Shield,
  Sliders,
  Sparkles,
  Trash2,
  Upload,
  X,
} from 'lucide-react';
import { THEME_PRESETS } from '../data/themes';
import type {
  AppSettings,
  DefaultDownloadQuality,
  ThemeConfig,
  UpdateCheckState,
} from '../types';

type SettingsSection = 'playback' | 'qol' | 'appearance' | 'dock' | 'system' | 'privacy';

interface SettingsViewProps {
  config: ThemeConfig;
  onChangeTheme: (next: ThemeConfig) => void;
  settings: AppSettings;
  onUpdateSettings: (patch: Partial<AppSettings>) => void;
  sleepTimerLabel: string;
  onSetSleepTimer: (mins: number) => void;
  watchedCount: number;
  subscriptionsCount: number;
  onClearAllHistory: () => void;
  onResetAlgorithmCache: () => void;
  onClearMediaCache: () => void;
  onExportBackup: () => void;
  onImportBackup: (rawJson: string) => void;
  onImportSubscriptions: (rawText: string, fileName: string) => void;
  updateState: UpdateCheckState;
  onCheckUpdates: () => void;
  onResetAllSettings: () => void;
  onOpenShortcuts: () => void;
  statusMessage: string | null;
}

const SECTIONS: Array<{
  id: SettingsSection;
  label: string;
  subtitle: string;
  icon: typeof Play;
}> = [
  { id: 'playback', label: 'Playback & Player', subtitle: 'SponsorBlock, Resume, Captions', icon: Play },
  { id: 'qol', label: 'Quality of Life', subtitle: 'Enable or disable extra features', icon: Sparkles },
  { id: 'appearance', label: 'Appearance', subtitle: 'Themes, Mica & Acrylic glass', icon: Palette },
  { id: 'dock', label: 'Floating Dock', subtitle: 'Length, thickness & presets', icon: Dock },
  { id: 'system', label: 'System & Tray', subtitle: 'Tray minimize & media keys', icon: Monitor },
  { id: 'privacy', label: 'Privacy & Data', subtitle: 'History, algorithm & cache', icon: Shield },
];

const EQ_PRESETS = ['Flat', 'Bass Boost', 'Vocal', 'Cinema', 'Night'];

const DOWNLOAD_PRESETS = [
  'C:\\Users\\You\\Videos\\WinTube',
  'C:\\Users\\You\\Downloads\\WinTube',
  'C:\\Users\\You\\Music\\WinTube',
];

function SettingToggleRow({
  title,
  description,
  badge,
  checked,
  onToggle,
}: {
  title: string;
  description: string;
  badge?: string;
  checked: boolean;
  onToggle: () => void;
}) {
  return (
    <div
      onClick={onToggle}
      role="button"
      tabIndex={0}
      onKeyDown={(e) => {
        if (e.key === 'Enter' || e.key === ' ') {
          e.preventDefault();
          onToggle();
        }
      }}
      className="glass-panel flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between rounded-2xl p-4 hover:bg-white/[0.06] transition-colors cursor-pointer"
    >
      <div className="space-y-1 min-w-0 flex-1">
        <div className="flex flex-wrap items-center gap-2">
          <span className="text-sm font-bold text-white">{title}</span>
          {badge && (
            <span
              className={`rounded-md border px-2 py-0.5 text-[10px] font-bold ${
                checked ? 'text-white' : 'border-white/15 bg-white/10 text-slate-300'
              }`}
              style={
                checked
                  ? { backgroundColor: 'var(--at-accent-soft)', borderColor: 'var(--at-accent)' }
                  : undefined
              }
            >
              {badge}
            </span>
          )}
        </div>
        <p className="text-xs leading-relaxed text-slate-400">{description}</p>
      </div>

      <button
        type="button"
        role="switch"
        aria-checked={checked}
        onClick={(e) => {
          e.stopPropagation();
          onToggle();
        }}
        className={`relative inline-flex h-6 w-12 shrink-0 items-center rounded-full border transition-colors cursor-pointer ${
          checked ? 'border-white/25' : 'bg-white/10 border-white/15'
        }`}
        style={checked ? { backgroundColor: 'var(--at-accent)' } : undefined}
      >
        <span
          className={`inline-block h-4 w-4 transform rounded-full bg-white shadow transition-transform ${
            checked ? 'translate-x-7' : 'translate-x-1'
          }`}
        />
      </button>
    </div>
  );
}

export function SettingsView({
  config,
  onChangeTheme,
  settings,
  onUpdateSettings,
  sleepTimerLabel,
  onSetSleepTimer,
  watchedCount,
  subscriptionsCount,
  onClearAllHistory,
  onResetAlgorithmCache,
  onClearMediaCache,
  onExportBackup,
  onImportBackup,
  onImportSubscriptions,
  updateState,
  onCheckUpdates,
  onResetAllSettings,
  onOpenShortcuts,
  statusMessage,
}: SettingsViewProps) {
  const [activeSection, setActiveSection] = useState<SettingsSection>('playback');
  const [dirInput, setDirInput] = useState(settings.downloadDir);
  const [muteChannelInput, setMuteChannelInput] = useState('');
  const [keywordInput, setKeywordInput] = useState('');
  const fileInputRef = useRef<HTMLInputElement>(null);
  const subsImportRef = useRef<HTMLInputElement>(null);

  const handleSaveDownloadDir = () => {
    const trimmed = dirInput.trim();
    if (!trimmed) return;
    onUpdateSettings({ downloadDir: trimmed });
  };

  return (
    <div className="space-y-5 pb-10">
      {/* Header matching native settings_view.slint */}
      <div className="flex flex-wrap items-center justify-between gap-4">
        <div>
          <h1 className="font-display text-2xl font-bold tracking-tight text-white">Settings</h1>
          <p className="mt-1 text-xs sm:text-sm text-slate-400">
            Customize playback, SponsorBlock, system tray, floating dock, and privacy controls.
          </p>
        </div>

        <button
          type="button"
          onClick={() => {
            onResetAllSettings();
            setDirInput('C:\\Users\\You\\Videos\\WinTube');
          }}
          className="glass-panel inline-flex items-center gap-2 rounded-xl border border-white/20 px-4 py-2 text-xs font-semibold text-slate-100 hover:border-rose-500 hover:bg-rose-500/20 hover:text-white transition-colors cursor-pointer"
        >
          <RotateCcw className="h-3.5 w-3.5" />
          <span>Reset All to Defaults</span>
        </button>
      </div>

      {statusMessage && (
        <div
          className="rounded-xl border px-4 py-2.5 text-xs font-semibold text-white"
          style={{ backgroundColor: 'var(--at-accent-soft)', borderColor: 'var(--at-accent)' }}
        >
          {statusMessage}
        </div>
      )}

      {/* Two-Pane Windows 11 Settings Layout */}
      <div className="grid grid-cols-1 gap-6 lg:grid-cols-[246px_minmax(0,1fr)] items-start">
        {/* Left Category Rail */}
        <nav className="glass-panel rounded-2xl p-2.5 space-y-1.5" aria-label="Settings sections">
          {SECTIONS.map((sec) => {
            const Icon = sec.icon;
            const active = activeSection === sec.id;
            return (
              <button
                key={sec.id}
                type="button"
                onClick={() => setActiveSection(sec.id)}
                className={`relative flex w-full items-center gap-3 rounded-xl border px-3.5 py-2.5 text-left transition-colors cursor-pointer ${
                  active
                    ? 'text-white'
                    : 'border-transparent text-slate-300 hover:bg-white/[0.06] hover:text-white'
                }`}
                style={
                  active
                    ? { backgroundColor: 'var(--at-accent-soft)', borderColor: 'var(--at-accent)' }
                    : undefined
                }
              >
                {active && (
                  <span
                    className="absolute left-0 top-2.5 bottom-2.5 w-[3px] rounded-full"
                    style={{ backgroundColor: 'var(--at-accent)' }}
                  />
                )}
                <Icon
                  className="h-4 w-4 shrink-0"
                  style={active ? { color: 'var(--at-accent-text)' } : undefined}
                />
                <div className="min-w-0 flex-1">
                  <div className="text-xs font-bold truncate">{sec.label}</div>
                  <div className="text-[10px] text-slate-400 truncate">{sec.subtitle}</div>
                </div>
              </button>
            );
          })}
        </nav>

        {/* Right Active Panel */}
        <div className="space-y-4">
          {activeSection === 'playback' && (
            <section className="space-y-3">
              <h2 className="font-display text-lg font-bold text-white">Playback &amp; Player</h2>

              <SettingToggleRow
                title="SponsorBlock Auto-Skip"
                description="Automatically skips sponsored segments, intros, outros, and self-promotions using the public SponsorBlock API and shows color markers on the scrubber bar."
                badge={settings.sponsorblockEnabled ? 'Active' : 'Off'}
                checked={settings.sponsorblockEnabled}
                onToggle={() =>
                  onUpdateSettings({ sponsorblockEnabled: !settings.sponsorblockEnabled })
                }
              />

              {settings.sponsorblockEnabled && (
                <div className="glass-panel rounded-2xl p-4 space-y-2.5">
                  <div className="text-xs font-bold text-white">SponsorBlock Categories to Skip</div>
                  <div className="grid grid-cols-2 gap-2 sm:grid-cols-5">
                    {(
                      [
                        ['sbSponsor', 'Sponsor'],
                        ['sbIntro', 'Intro'],
                        ['sbOutro', 'Outro'],
                        ['sbSelfpromo', 'Self-Promo'],
                        ['sbInteraction', 'Interaction'],
                      ] as const
                    ).map(([key, label]) => {
                      const on = settings[key];
                      return (
                        <button
                          key={key}
                          type="button"
                          onClick={() => onUpdateSettings({ [key]: !on })}
                          className={`rounded-lg border py-2 text-xs font-semibold transition-colors cursor-pointer ${
                            on
                              ? 'text-white'
                              : 'border-white/10 bg-white/5 text-slate-400 hover:text-white'
                          }`}
                          style={
                            on
                              ? {
                                  backgroundColor: 'var(--at-accent-soft)',
                                  borderColor: 'var(--at-accent)',
                                }
                              : undefined
                          }
                        >
                          {label}
                        </button>
                      );
                    })}
                  </div>
                </div>
              )}

              <SettingToggleRow
                title="DeArrow Clean Titles"
                description="Replaces sensational or clickbait YouTube video titles with clear, crowdsourced titles from the DeArrow community database."
                badge={settings.dearrowEnabled ? 'On' : 'Off'}
                checked={settings.dearrowEnabled}
                onToggle={() => onUpdateSettings({ dearrowEnabled: !settings.dearrowEnabled })}
              />

              <div className="glass-panel rounded-2xl p-4 space-y-3">
                <div>
                  <div className="text-sm font-bold text-white">
                    Audio Equalizer (Live 5-Band DSP)
                  </div>
                  <p className="text-xs text-slate-400">
                    Switches audio EQ profile instantly without interrupting playback.
                  </p>
                </div>
                <div className="grid grid-cols-2 gap-2 sm:grid-cols-5">
                  {EQ_PRESETS.map((name, idx) => {
                    const active = settings.eqPreset === idx;
                    return (
                      <button
                        key={name}
                        type="button"
                        onClick={() => onUpdateSettings({ eqPreset: idx })}
                        className={`rounded-lg border py-2 text-xs font-semibold transition-colors cursor-pointer ${
                          active
                            ? 'text-white'
                            : 'border-white/10 bg-white/5 text-slate-300 hover:text-white'
                        }`}
                        style={
                          active
                            ? {
                                backgroundColor: 'var(--at-accent)',
                                borderColor: 'var(--at-accent)',
                              }
                            : undefined
                        }
                      >
                        {name}
                      </button>
                    );
                  })}
                </div>
              </div>

              <SettingToggleRow
                title="Adaptive Loudness Normalization"
                description="Automatically evens out volume differences between quiet podcasts and loud music videos with built-in soft-clipping protection."
                badge={settings.loudnessNorm ? 'On' : 'Off'}
                checked={settings.loudnessNorm}
                onToggle={() => onUpdateSettings({ loudnessNorm: !settings.loudnessNorm })}
              />

              <div className="glass-panel rounded-2xl p-4 space-y-3">
                <div>
                  <div className="text-sm font-bold text-white">Sleep Timer</div>
                  <p
                    className="text-xs"
                    style={sleepTimerLabel ? { color: 'var(--at-accent-text)' } : undefined}
                  >
                    {sleepTimerLabel
                      ? `Active countdown: ${sleepTimerLabel}`
                      : 'Automatically pauses playback after a chosen duration or at the end of the current video.'}
                  </p>
                </div>
                <div className="grid grid-cols-2 gap-2 sm:grid-cols-5">
                  {[
                    { label: 'Off', mins: 0 },
                    { label: '15 min', mins: 15 },
                    { label: '30 min', mins: 30 },
                    { label: '60 min', mins: 60 },
                    { label: 'End of Video', mins: -1 },
                  ].map((opt) => (
                    <button
                      key={opt.label}
                      type="button"
                      onClick={() => onSetSleepTimer(opt.mins)}
                      className="rounded-lg border border-white/10 bg-white/5 py-2 text-[11px] font-semibold text-white hover:bg-white/15 cursor-pointer"
                    >
                      {opt.label}
                    </button>
                  ))}
                </div>
              </div>

              <SettingToggleRow
                title="Resume Where You Left Off"
                description="Remembers your exact playback timestamp locally for every video and automatically resumes where you stopped."
                badge={settings.resumePlayback ? 'Active' : 'Off'}
                checked={settings.resumePlayback}
                onToggle={() => onUpdateSettings({ resumePlayback: !settings.resumePlayback })}
              />

              <SettingToggleRow
                title="Auto-Play Up Next"
                description="Automatically plays the next queued or recommended video after a 5-second glass countdown when a video finishes."
                checked={settings.autoplayUpNext}
                onToggle={() => onUpdateSettings({ autoplayUpNext: !settings.autoplayUpNext })}
              />

              <SettingToggleRow
                title="Ambient Mode"
                description="Casts a soft, cinematic glow behind the player stage sampled from the active video."
                checked={settings.ambientMode}
                onToggle={() => onUpdateSettings({ ambientMode: !settings.ambientMode })}
              />

              <SettingToggleRow
                title="Closed Captions / Subtitles (CC)"
                description="Enables native subtitles above or inside the player when captions are available."
                checked={settings.captionsEnabled}
                onToggle={() => onUpdateSettings({ captionsEnabled: !settings.captionsEnabled })}
              />

              <div className="glass-panel flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between rounded-2xl p-4">
                <div>
                  <div className="text-sm font-bold text-white">Subtitle Font Size</div>
                  <p className="text-xs text-slate-400">
                    Adjust the size of subtitle text overlay.
                  </p>
                </div>
                <div className="flex items-center gap-2">
                  {(
                    [
                      [14, 'Small'],
                      [18, 'Medium'],
                      [24, 'Large'],
                    ] as const
                  ).map(([sz, label]) => {
                    const active = settings.captionFontSize === sz;
                    return (
                      <button
                        key={sz}
                        type="button"
                        onClick={() => onUpdateSettings({ captionFontSize: sz })}
                        className={`rounded-lg border px-4 py-2 text-xs font-semibold text-white cursor-pointer ${
                          active ? '' : 'border-white/10 bg-white/5 hover:bg-white/15'
                        }`}
                        style={
                          active
                            ? {
                                backgroundColor: 'var(--at-accent)',
                                borderColor: 'var(--at-accent)',
                              }
                            : undefined
                        }
                      >
                        {label}
                      </button>
                    );
                  })}
                </div>
              </div>
            </section>
          )}

          {activeSection === 'appearance' && (
            <section className="space-y-4">
              <h2 className="font-display text-lg font-bold text-white">Appearance &amp; Themes</h2>

              <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                {THEME_PRESETS.map((preset) => {
                  const selected = config.presetId === preset.id;
                  return (
                    <button
                      key={preset.id}
                      type="button"
                      onClick={() => onChangeTheme({ ...config, presetId: preset.id })}
                      className={`glass-panel flex items-start justify-between gap-4 rounded-2xl p-4 text-left transition-all cursor-pointer ${
                        selected ? 'border-white/30 ring-1 ring-white/20' : 'hover:border-white/15'
                      }`}
                      style={selected ? { backgroundColor: preset.accentSoft } : undefined}
                    >
                      <div className="flex items-center gap-3.5">
                        <span
                          className="h-8 w-8 shrink-0 rounded-full border border-white/20"
                          style={{ backgroundColor: preset.accent }}
                        />
                        <div className="space-y-0.5">
                          <div className="font-display text-sm font-bold text-white">
                            {preset.name}
                          </div>
                          <p className="text-xs text-slate-300">{preset.subtitle}</p>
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

              <div className="glass-panel rounded-2xl p-5 space-y-4">
                <div className="flex items-center gap-2 text-sm font-bold text-white">
                  <Sliders className="h-4 w-4 text-slate-400" />
                  <span>Windows Desktop Glass Vibrancy</span>
                </div>

                <div className="grid grid-cols-3 gap-2.5">
                  {(
                    [
                      ['mica', 'Windows 11 Mica'],
                      ['acrylic', 'Acrylic Glass'],
                      ['solid', 'Solid OLED'],
                    ] as const
                  ).map(([mode, label]) => (
                    <button
                      key={mode}
                      type="button"
                      onClick={() => onChangeTheme({ ...config, vibrancyMode: mode })}
                      className={`rounded-xl border py-2.5 text-xs font-semibold transition-colors cursor-pointer ${
                        config.vibrancyMode === mode
                          ? 'text-white'
                          : 'border-white/10 bg-white/5 text-slate-300 hover:text-white'
                      }`}
                      style={
                        config.vibrancyMode === mode
                          ? {
                              backgroundColor: 'var(--at-accent-soft)',
                              borderColor: 'var(--at-accent)',
                            }
                          : undefined
                      }
                    >
                      {label}
                    </button>
                  ))}
                </div>

                <div className="grid grid-cols-1 gap-5 pt-2 sm:grid-cols-2">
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
                      <span className="font-mono tabular-nums text-white">
                        {config.blurRadius}px
                      </span>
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
              </div>
            </section>
          )}

          {activeSection === 'dock' && (
            <section className="space-y-4">
              <h2 className="font-display text-lg font-bold text-white">Floating Dock</h2>

              <div className="glass-panel rounded-2xl p-5 space-y-5">
                <div className="flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between">
                  <div>
                    <div className="text-sm font-bold text-white">Quick Size Presets</div>
                    <p className="text-xs text-slate-400">
                      Resize the bottom navigation dock length and thickness in real time.
                    </p>
                  </div>

                  <div className="flex items-center gap-2">
                    {(
                      [
                        ['Compact', 500, 48],
                        ['Default', 632, 58],
                        ['Wide', 800, 66],
                      ] as const
                    ).map(([label, w, h]) => {
                      const active = settings.dockWidth === w && settings.dockHeight === h;
                      return (
                        <button
                          key={label}
                          type="button"
                          onClick={() => onUpdateSettings({ dockWidth: w, dockHeight: h })}
                          className={`rounded-lg border px-3.5 py-1.5 text-xs font-semibold text-white cursor-pointer ${
                            active ? '' : 'border-white/10 bg-white/5 hover:bg-white/15'
                          }`}
                          style={
                            active
                              ? {
                                  backgroundColor: 'var(--at-accent-soft)',
                                  borderColor: 'var(--at-accent)',
                                }
                              : undefined
                          }
                        >
                          {label}
                        </button>
                      );
                    })}
                  </div>
                </div>

                {/* Dock Width Slider */}
                <div className="space-y-2 border-t border-white/10 pt-4">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div>
                      <div className="text-xs font-bold text-white">Dock Length (Width)</div>
                      <p className="text-[11px] text-slate-400">
                        Controls how wide the floating dock spans horizontally (440 px – 960 px).
                      </p>
                    </div>
                    <div className="flex items-center gap-1.5">
                      <button
                        type="button"
                        onClick={() =>
                          onUpdateSettings({ dockWidth: Math.max(440, settings.dockWidth - 20) })
                        }
                        className="h-7 w-7 rounded-md border border-white/15 bg-white/10 text-sm font-bold text-white hover:bg-white/20 cursor-pointer"
                      >
                        −
                      </button>
                      <span
                        className="min-w-[68px] rounded-md border px-2.5 py-1 text-center font-mono text-xs font-bold text-white"
                        style={{
                          backgroundColor: 'var(--at-accent-soft)',
                          borderColor: 'var(--at-accent)',
                        }}
                      >
                        {settings.dockWidth} px
                      </span>
                      <button
                        type="button"
                        onClick={() =>
                          onUpdateSettings({ dockWidth: Math.min(960, settings.dockWidth + 20) })
                        }
                        className="h-7 w-7 rounded-md border border-white/15 bg-white/10 text-sm font-bold text-white hover:bg-white/20 cursor-pointer"
                      >
                        +
                      </button>
                    </div>
                  </div>
                  <input
                    type="range"
                    min={440}
                    max={960}
                    step={20}
                    value={settings.dockWidth}
                    onChange={(e) => onUpdateSettings({ dockWidth: parseInt(e.target.value, 10) })}
                    className="w-full accent-white cursor-pointer"
                  />
                </div>

                {/* Dock Height Slider */}
                <div className="space-y-2 border-t border-white/10 pt-4">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div>
                      <div className="text-xs font-bold text-white">Dock Thickness (Height)</div>
                      <p className="text-[11px] text-slate-400">
                        Controls the vertical height and folded circle diameter (44 px – 84 px).
                      </p>
                    </div>
                    <div className="flex items-center gap-1.5">
                      <button
                        type="button"
                        onClick={() =>
                          onUpdateSettings({ dockHeight: Math.max(44, settings.dockHeight - 2) })
                        }
                        className="h-7 w-7 rounded-md border border-white/15 bg-white/10 text-sm font-bold text-white hover:bg-white/20 cursor-pointer"
                      >
                        −
                      </button>
                      <span
                        className="min-w-[68px] rounded-md border px-2.5 py-1 text-center font-mono text-xs font-bold text-white"
                        style={{
                          backgroundColor: 'var(--at-accent-soft)',
                          borderColor: 'var(--at-accent)',
                        }}
                      >
                        {settings.dockHeight} px
                      </span>
                      <button
                        type="button"
                        onClick={() =>
                          onUpdateSettings({ dockHeight: Math.min(84, settings.dockHeight + 2) })
                        }
                        className="h-7 w-7 rounded-md border border-white/15 bg-white/10 text-sm font-bold text-white hover:bg-white/20 cursor-pointer"
                      >
                        +
                      </button>
                    </div>
                  </div>
                  <input
                    type="range"
                    min={44}
                    max={84}
                    step={2}
                    value={settings.dockHeight}
                    onChange={(e) => onUpdateSettings({ dockHeight: parseInt(e.target.value, 10) })}
                    className="w-full accent-white cursor-pointer"
                  />
                </div>
              </div>
            </section>
          )}

          {activeSection === 'system' && (
            <section className="space-y-3">
              <h2 className="font-display text-lg font-bold text-white">System &amp; Window</h2>

              <SettingToggleRow
                title="Minimize to System Tray"
                description="When enabled, closing the native Windows app hides WinTube to the taskbar notification tray so audio continues playing in the background."
                badge={settings.minimizeToTray ? 'On' : 'Off'}
                checked={settings.minimizeToTray}
                onToggle={() => onUpdateSettings({ minimizeToTray: !settings.minimizeToTray })}
              />

              <div className="glass-panel rounded-2xl p-4 space-y-3">
                <div>
                  <div className="text-sm font-bold text-white">Offline Download Folder</div>
                  <p className="text-xs text-slate-400">
                    Choose where WinTube saves downloaded MP4 videos and M4A audio files.
                  </p>
                </div>

                <div className="flex flex-wrap items-center gap-2">
                  <input
                    type="text"
                    value={dirInput}
                    onChange={(e) => setDirInput(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === 'Enter') handleSaveDownloadDir();
                    }}
                    placeholder="C:\Users\...\Videos\WinTube"
                    className="glass-panel flex-1 min-w-[220px] rounded-xl px-3.5 py-2 font-mono text-xs text-white focus:border-white/30 focus:outline-none"
                  />
                  <button
                    type="button"
                    onClick={handleSaveDownloadDir}
                    className="rounded-xl px-4 py-2 text-xs font-bold text-white cursor-pointer"
                    style={{ backgroundColor: 'var(--at-accent)' }}
                  >
                    Save
                  </button>
                  <button
                    type="button"
                    onClick={handleSaveDownloadDir}
                    className="inline-flex items-center gap-1.5 rounded-xl border border-white/15 bg-white/10 px-3.5 py-2 text-xs font-semibold text-white hover:bg-white/15 cursor-pointer"
                  >
                    <FolderOpen className="h-3.5 w-3.5" />
                    <span>Apply</span>
                  </button>
                </div>

                <div className="flex flex-wrap items-center gap-2 pt-1">
                  <span className="text-[11px] text-slate-400">Quick presets:</span>
                  {DOWNLOAD_PRESETS.map((preset) => {
                    const label = preset.replace('C:\\Users\\You\\', '');
                    return (
                      <button
                        key={preset}
                        type="button"
                        onClick={() => {
                          setDirInput(preset);
                          onUpdateSettings({ downloadDir: preset });
                        }}
                        className="rounded-lg border border-white/10 bg-white/5 px-3 py-1.5 font-mono text-[11px] font-semibold text-slate-200 hover:bg-white/15 cursor-pointer"
                      >
                        {label}
                      </button>
                    );
                  })}
                </div>
              </div>

              <div className="glass-panel rounded-2xl p-4 space-y-2.5">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="text-sm font-bold text-white">
                    Hardware Media Keys &amp; Shortcuts
                  </div>
                  <button
                    type="button"
                    onClick={onOpenShortcuts}
                    className="rounded-lg border border-white/15 bg-white/10 px-3 py-1 text-[11px] font-semibold text-white hover:bg-white/20 cursor-pointer"
                  >
                    View Shortcuts (?)
                  </button>
                </div>
                <p className="text-xs leading-relaxed text-slate-400">
                  Keyboard and headset media keys (Play/Pause, Next Track, Previous Track, Stop) work globally even while WinTube is in the background or minimized to the system tray.
                </p>
                <p className="font-mono text-[11px] leading-relaxed text-slate-400">
                  In-app shortcuts: Ctrl+V (Open YouTube Link) · Space/K (Play/Pause) · J/L (-10s/+10s) · M (Mute) · C (Captions) · T (Theater) · F (Fullscreen) · P (PiP)
                </p>
              </div>
            </section>
          )}

          {activeSection === 'privacy' && (
            <section className="space-y-3">
              <h2 className="font-display text-lg font-bold text-white">Privacy &amp; Local Data</h2>

              <SettingToggleRow
                title="Watch & Search History"
                description="Saves watched videos and recent searches locally so you can access the History tab and quick search chips. Nothing is uploaded to Google."
                badge={settings.historyEnabled ? 'On' : 'Paused'}
                checked={settings.historyEnabled}
                onToggle={() => onUpdateSettings({ historyEnabled: !settings.historyEnabled })}
              />

              <div className="glass-panel rounded-2xl p-4 space-y-4">
                <div className="flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between">
                  <div>
                    <div className="text-sm font-bold text-white">
                      Clear Watch, Search &amp; Resume History
                    </div>
                    <p className="text-xs text-slate-400">
                      Deletes {watchedCount} watched videos, all saved search chips, and saved resume timestamps. Keeps your {subscriptionsCount} local subscriptions and playlists.
                    </p>
                  </div>
                  <button
                    type="button"
                    onClick={onClearAllHistory}
                    className="inline-flex shrink-0 items-center justify-center gap-1.5 rounded-xl border border-rose-500 bg-rose-500/20 px-4 py-2 text-xs font-bold text-white hover:bg-rose-500 transition-colors cursor-pointer"
                  >
                    <Trash2 className="h-3.5 w-3.5" />
                    <span>Clear History</span>
                  </button>
                </div>

                <div className="border-t border-white/10 pt-4 flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between">
                  <div>
                    <div className="text-sm font-bold text-white">Reset Home Algorithm Feed</div>
                    <p className="text-xs text-slate-400">
                      Resets your personalized Home feed back to default YouTube discovery.
                    </p>
                  </div>
                  <button
                    type="button"
                    onClick={onResetAlgorithmCache}
                    className="inline-flex shrink-0 items-center justify-center gap-1.5 rounded-xl border border-white/20 bg-white/10 px-4 py-2 text-xs font-semibold text-white hover:bg-white/20 cursor-pointer"
                  >
                    <RotateCcw className="h-3.5 w-3.5" />
                    <span>Reset Algorithm</span>
                  </button>
                </div>

                <div className="border-t border-white/10 pt-4 flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between">
                  <div>
                    <div className="text-sm font-bold text-white">
                      Clear Metadata &amp; Stream Cache
                    </div>
                    <p className="text-xs text-slate-400">
                      Purges cached video metadata and stream manifests and reloads fresh data.
                    </p>
                  </div>
                  <button
                    type="button"
                    onClick={onClearMediaCache}
                    className="inline-flex shrink-0 items-center justify-center gap-1.5 rounded-xl border border-white/20 bg-white/10 px-4 py-2 text-xs font-semibold text-white hover:bg-white/20 cursor-pointer"
                  >
                    <Database className="h-3.5 w-3.5" />
                    <span>Clear Media Cache</span>
                  </button>
                </div>

                <div className="border-t border-white/10 pt-4 flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between">
                  <div>
                    <div className="text-sm font-bold text-white">
                      Backup &amp; Restore Library (JSON)
                    </div>
                    <p className="text-xs text-slate-400">
                      Saves or restores all playlists, local subscriptions, watch history, resume timestamps, and settings to WinTube_Backup.json.
                    </p>
                  </div>
                  <div className="flex items-center gap-2 shrink-0">
                    <button
                      type="button"
                      onClick={onExportBackup}
                      className="inline-flex items-center gap-1.5 rounded-xl border px-3.5 py-2 text-xs font-bold text-white cursor-pointer"
                      style={{
                        backgroundColor: 'var(--at-accent-soft)',
                        borderColor: 'var(--at-accent)',
                      }}
                    >
                      <HardDriveDownload className="h-3.5 w-3.5" />
                      <span>Export JSON</span>
                    </button>

                    <input
                      ref={fileInputRef}
                      type="file"
                      accept="application/json,.json"
                      className="hidden"
                      onChange={(e) => {
                        const file = e.target.files?.[0];
                        if (!file) return;
                        void file.text().then((txt) => onImportBackup(txt));
                        e.target.value = '';
                      }}
                    />
                    <button
                      type="button"
                      onClick={() => fileInputRef.current?.click()}
                      className="inline-flex items-center gap-1.5 rounded-xl border border-white/20 bg-white/10 px-3.5 py-2 text-xs font-semibold text-white hover:bg-white/20 cursor-pointer"
                    >
                      <Upload className="h-3.5 w-3.5" />
                      <span>Restore JSON</span>
                    </button>
                  </div>
                </div>

                <div className="border-t border-white/10 pt-4 flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between">
                  <div>
                    <div className="text-sm font-bold text-white">
                      Reset All Settings to Defaults
                    </div>
                    <p className="text-xs text-slate-400">
                      Restores theme, Windows glass, floating dock size, playback toggles (SponsorBlock On, Resume On, History On, Minimize to Tray Off), and subtitle size to default values.
                    </p>
                  </div>
                  <button
                    type="button"
                    onClick={() => {
                      onResetAllSettings();
                      setDirInput('C:\\Users\\You\\Videos\\WinTube');
                    }}
                    className="inline-flex shrink-0 items-center justify-center gap-1.5 rounded-xl border border-rose-500 bg-rose-500/20 px-4 py-2 text-xs font-bold text-white hover:bg-rose-500 transition-colors cursor-pointer"
                  >
                    <RotateCcw className="h-3.5 w-3.5" />
                    <span>Reset to Defaults</span>
                  </button>
                </div>
              </div>
            </section>
          )}

          {activeSection === 'qol' && (
            <section className="space-y-5">
              <div>
                <h2 className="font-display text-lg font-bold text-white">Quality of Life</h2>
                <p className="mt-0.5 text-xs text-slate-400">
                  Enable or disable each desktop quality-of-life feature individually. Changes apply immediately and save locally.
                </p>
              </div>

              {/* Group 1: Playback & Viewing */}
              <div className="space-y-2.5">
                <h3 className="text-xs font-bold uppercase tracking-wider text-slate-400">
                  Playback &amp; Viewing
                </h3>

                <SettingToggleRow
                  title="Hold-to-Boost Speed (2×)"
                  description="Hold Space or left-click on the video stage to jump to 2× speed temporarily, then snap back on release."
                  badge={settings.holdBoostEnabled ? 'On' : 'Off'}
                  checked={settings.holdBoostEnabled}
                  onToggle={() =>
                    onUpdateSettings({ holdBoostEnabled: !settings.holdBoostEnabled })
                  }
                />

                <SettingToggleRow
                  title="Double-Click Edges to Seek"
                  description="Double-click the left or right third of the video to jump -10s / +10s with a ripple badge. Center still toggles fullscreen."
                  badge={settings.doubleClickSeekEnabled ? 'On' : 'Off'}
                  checked={settings.doubleClickSeekEnabled}
                  onToggle={() =>
                    onUpdateSettings({ doubleClickSeekEnabled: !settings.doubleClickSeekEnabled })
                  }
                />

                <SettingToggleRow
                  title="Arrow Key Volume, Scroll Wheel & 0–9 Jump"
                  description="Use ↑/↓ or mouse wheel over the player for ±5% volume steps, and press 0–9 to jump to 0%–90% of the video."
                  badge={settings.arrowVolumeEnabled ? 'On' : 'Off'}
                  checked={settings.arrowVolumeEnabled}
                  onToggle={() =>
                    onUpdateSettings({ arrowVolumeEnabled: !settings.arrowVolumeEnabled })
                  }
                />

                <SettingToggleRow
                  title="Timestamped Note Bookmarks"
                  description="Shows a quick note card under the player so you can drop clickable timestamps and short labels at any moment."
                  badge={settings.timestampNotesEnabled ? 'On' : 'Off'}
                  checked={settings.timestampNotesEnabled}
                  onToggle={() =>
                    onUpdateSettings({ timestampNotesEnabled: !settings.timestampNotesEnabled })
                  }
                />

                <SettingToggleRow
                  title="Auto-Pause on Hide / Unplug"
                  description="Automatically pauses playback when the window is hidden/locked or when an audio output device disconnects."
                  badge={settings.autoPauseHiddenEnabled ? 'On' : 'Off'}
                  checked={settings.autoPauseHiddenEnabled}
                  onToggle={() =>
                    onUpdateSettings({ autoPauseHiddenEnabled: !settings.autoPauseHiddenEnabled })
                  }
                />
              </div>

              {/* Group 2: Discovery, Search & Library */}
              <div className="space-y-2.5 pt-2">
                <h3 className="text-xs font-bold uppercase tracking-wider text-slate-400">
                  Discovery, Search &amp; Library
                </h3>

                <SettingToggleRow
                  title="One-Click Watch Later Button"
                  description="Adds a quick Watch Later clock icon on video card thumbnails and inside the context menu, saved to a built-in Watch Later playlist."
                  badge={settings.watchLaterEnabled ? 'On' : 'Off'}
                  checked={settings.watchLaterEnabled}
                  onToggle={() =>
                    onUpdateSettings({ watchLaterEnabled: !settings.watchLaterEnabled })
                  }
                />

                <SettingToggleRow
                  title="Hide Already-Watched Videos"
                  description="Filters out videos already in your local watch history from Home, Search, and Channel grids."
                  badge={settings.hideWatchedEnabled ? 'On' : 'Off'}
                  checked={settings.hideWatchedEnabled}
                  onToggle={() =>
                    onUpdateSettings({ hideWatchedEnabled: !settings.hideWatchedEnabled })
                  }
                />

                <SettingToggleRow
                  title="Channel Mute & Keyword Filtering"
                  description="Hides muted channels and videos matching blocked keywords from Home, Search, and Channel feeds."
                  badge={settings.channelFilterEnabled ? 'On' : 'Off'}
                  checked={settings.channelFilterEnabled}
                  onToggle={() =>
                    onUpdateSettings({ channelFilterEnabled: !settings.channelFilterEnabled })
                  }
                />

                {settings.channelFilterEnabled && (
                  <div className="glass-panel rounded-2xl p-4 space-y-4">
                    <div className="space-y-2">
                      <div className="text-xs font-bold text-white">Muted Channels</div>
                      <form
                        onSubmit={(e) => {
                          e.preventDefault();
                          const val = muteChannelInput.trim();
                          if (!val) return;
                          if (
                            !settings.mutedChannels.some(
                              (c) => c.toLowerCase() === val.toLowerCase()
                            )
                          ) {
                            onUpdateSettings({ mutedChannels: [...settings.mutedChannels, val] });
                          }
                          setMuteChannelInput('');
                        }}
                        className="flex gap-2"
                      >
                        <input
                          type="text"
                          value={muteChannelInput}
                          onChange={(e) => setMuteChannelInput(e.target.value)}
                          placeholder="Channel name to mute…"
                          className="glass-panel flex-1 rounded-xl px-3 py-1.5 text-xs text-white placeholder:text-slate-400 focus:outline-none"
                        />
                        <button
                          type="submit"
                          className="inline-flex items-center gap-1 rounded-xl px-3 py-1.5 text-xs font-bold text-white cursor-pointer"
                          style={{ backgroundColor: 'var(--at-accent)' }}
                        >
                          <Plus className="h-3.5 w-3.5" />
                          <span>Mute</span>
                        </button>
                      </form>
                      {settings.mutedChannels.length > 0 && (
                        <div className="flex flex-wrap gap-1.5">
                          {settings.mutedChannels.map((ch) => (
                            <span
                              key={ch}
                              className="inline-flex items-center gap-1 rounded-full border border-white/15 bg-white/5 pl-2.5 pr-1 py-0.5 text-[11px] text-slate-200"
                            >
                              <span>{ch}</span>
                              <button
                                type="button"
                                onClick={() =>
                                  onUpdateSettings({
                                    mutedChannels: settings.mutedChannels.filter((c) => c !== ch),
                                  })
                                }
                                className="rounded-full p-0.5 hover:bg-rose-500/30 hover:text-white cursor-pointer"
                                aria-label={`Unmute ${ch}`}
                              >
                                <X className="h-3 w-3" />
                              </button>
                            </span>
                          ))}
                        </div>
                      )}
                    </div>

                    <div className="border-t border-white/10 pt-3 space-y-2">
                      <div className="text-xs font-bold text-white">Blocked Title Keywords</div>
                      <form
                        onSubmit={(e) => {
                          e.preventDefault();
                          const val = keywordInput.trim();
                          if (!val) return;
                          if (
                            !settings.filteredKeywords.some(
                              (k) => k.toLowerCase() === val.toLowerCase()
                            )
                          ) {
                            onUpdateSettings({
                              filteredKeywords: [...settings.filteredKeywords, val],
                            });
                          }
                          setKeywordInput('');
                        }}
                        className="flex gap-2"
                      >
                        <input
                          type="text"
                          value={keywordInput}
                          onChange={(e) => setKeywordInput(e.target.value)}
                          placeholder='e.g. "reaction", "compilation"…'
                          className="glass-panel flex-1 rounded-xl px-3 py-1.5 text-xs text-white placeholder:text-slate-400 focus:outline-none"
                        />
                        <button
                          type="submit"
                          className="inline-flex items-center gap-1 rounded-xl px-3 py-1.5 text-xs font-bold text-white cursor-pointer"
                          style={{ backgroundColor: 'var(--at-accent)' }}
                        >
                          <Plus className="h-3.5 w-3.5" />
                          <span>Block</span>
                        </button>
                      </form>
                      {settings.filteredKeywords.length > 0 && (
                        <div className="flex flex-wrap gap-1.5">
                          {settings.filteredKeywords.map((kw) => (
                            <span
                              key={kw}
                              className="inline-flex items-center gap-1 rounded-full border border-white/15 bg-white/5 pl-2.5 pr-1 py-0.5 text-[11px] text-slate-200"
                            >
                              <span>{kw}</span>
                              <button
                                type="button"
                                onClick={() =>
                                  onUpdateSettings({
                                    filteredKeywords: settings.filteredKeywords.filter(
                                      (k) => k !== kw
                                    ),
                                  })
                                }
                                className="rounded-full p-0.5 hover:bg-rose-500/30 hover:text-white cursor-pointer"
                                aria-label={`Remove keyword ${kw}`}
                              >
                                <X className="h-3 w-3" />
                              </button>
                            </span>
                          ))}
                        </div>
                      )}
                    </div>
                  </div>
                )}

                <SettingToggleRow
                  title="Import YouTube Subscriptions (CSV / JSON)"
                  description="Enables importing subscriptions from Google Takeout subscriptions.csv or NewPipe JSON right into your local private feed."
                  badge={settings.importSubscriptionsEnabled ? 'On' : 'Off'}
                  checked={settings.importSubscriptionsEnabled}
                  onToggle={() =>
                    onUpdateSettings({
                      importSubscriptionsEnabled: !settings.importSubscriptionsEnabled,
                    })
                  }
                />

                {settings.importSubscriptionsEnabled && (
                  <div className="glass-panel flex flex-wrap items-center justify-between gap-3 rounded-2xl p-4">
                    <div className="text-xs text-slate-300">
                      Currently following{' '}
                      <span className="font-bold text-white">{subscriptionsCount}</span> local channels.
                    </div>
                    <input
                      ref={subsImportRef}
                      type="file"
                      accept=".csv,.json,text/csv,application/json"
                      className="hidden"
                      onChange={(e) => {
                        const file = e.target.files?.[0];
                        if (!file) return;
                        void file.text().then((txt) => onImportSubscriptions(txt, file.name));
                        e.target.value = '';
                      }}
                    />
                    <button
                      type="button"
                      onClick={() => subsImportRef.current?.click()}
                      className="inline-flex items-center gap-1.5 rounded-xl border px-3.5 py-2 text-xs font-bold text-white cursor-pointer"
                      style={{
                        backgroundColor: 'var(--at-accent-soft)',
                        borderColor: 'var(--at-accent)',
                      }}
                    >
                      <Upload className="h-3.5 w-3.5" />
                      <span>Import CSV / JSON</span>
                    </button>
                  </div>
                )}

                <SettingToggleRow
                  title="Playlist Search, Sort & Shuffle"
                  description="Shows search filtering, sorting options, and Shuffle Play inside the Playlists view."
                  badge={settings.playlistToolsEnabled ? 'On' : 'Off'}
                  checked={settings.playlistToolsEnabled}
                  onToggle={() =>
                    onUpdateSettings({ playlistToolsEnabled: !settings.playlistToolsEnabled })
                  }
                />

                <SettingToggleRow
                  title="Persist Queue Across Restarts"
                  description="Saves your active Up Next queue and last-played video locally so your session stays ready when reopening WinTube."
                  badge={settings.persistQueueEnabled ? 'On' : 'Off'}
                  checked={settings.persistQueueEnabled}
                  onToggle={() =>
                    onUpdateSettings({ persistQueueEnabled: !settings.persistQueueEnabled })
                  }
                />
              </div>

              {/* Group 3: Downloads & Desktop Integration */}
              <div className="space-y-2.5 pt-2">
                <h3 className="text-xs font-bold uppercase tracking-wider text-slate-400">
                  Downloads &amp; Desktop Integration
                </h3>

                <SettingToggleRow
                  title="Smart Download Naming & Default Quality"
                  description="Applies your chosen default download quality and filename template ({channel}, {title}, {quality}) to new downloads."
                  badge={settings.smartNamingEnabled ? 'On' : 'Off'}
                  checked={settings.smartNamingEnabled}
                  onToggle={() =>
                    onUpdateSettings({ smartNamingEnabled: !settings.smartNamingEnabled })
                  }
                />

                {settings.smartNamingEnabled && (
                  <div className="glass-panel grid grid-cols-1 gap-3 rounded-2xl p-4 sm:grid-cols-2">
                    <div className="space-y-1.5">
                      <label className="text-xs font-bold text-white">Default Quality</label>
                      <select
                        value={settings.defaultDownloadQuality}
                        onChange={(e) =>
                          onUpdateSettings({
                            defaultDownloadQuality: e.target.value as DefaultDownloadQuality,
                          })
                        }
                        className="glass-panel w-full rounded-xl px-3 py-2 text-xs text-white focus:outline-none cursor-pointer"
                      >
                        {(['2160p', '1080p', '720p', '480p', 'Audio M4A'] as const).map((q) => (
                          <option key={q} value={q} className="bg-slate-900">
                            {q}
                          </option>
                        ))}
                      </select>
                    </div>
                    <div className="space-y-1.5">
                      <label className="text-xs font-bold text-white">Filename Template</label>
                      <input
                        type="text"
                        value={settings.filenameTemplate}
                        onChange={(e) => onUpdateSettings({ filenameTemplate: e.target.value })}
                        placeholder="{channel} - {title} [{quality}]"
                        className="glass-panel w-full rounded-xl px-3 py-2 font-mono text-xs text-white focus:outline-none"
                      />
                    </div>
                  </div>
                )}

                <SettingToggleRow
                  title="Download Concurrency & Bandwidth Cap"
                  description="Limits how many downloads run simultaneously (1–3) and optionally caps total download speed."
                  badge={settings.downloadLimitsEnabled ? 'On' : 'Off'}
                  checked={settings.downloadLimitsEnabled}
                  onToggle={() =>
                    onUpdateSettings({ downloadLimitsEnabled: !settings.downloadLimitsEnabled })
                  }
                />

                {settings.downloadLimitsEnabled && (
                  <div className="glass-panel grid grid-cols-1 gap-4 rounded-2xl p-4 sm:grid-cols-2">
                    <div className="space-y-1.5">
                      <div className="text-xs font-bold text-white">Max Concurrent Downloads</div>
                      <div className="grid grid-cols-3 gap-2">
                        {([1, 2, 3] as const).map((n) => (
                          <button
                            key={n}
                            type="button"
                            onClick={() => onUpdateSettings({ maxConcurrentDownloads: n })}
                            className={`rounded-lg border py-1.5 text-xs font-bold text-white cursor-pointer ${
                              settings.maxConcurrentDownloads === n
                                ? ''
                                : 'border-white/10 bg-white/5 hover:bg-white/15'
                            }`}
                            style={
                              settings.maxConcurrentDownloads === n
                                ? {
                                    backgroundColor: 'var(--at-accent)',
                                    borderColor: 'var(--at-accent)',
                                  }
                                : undefined
                            }
                          >
                            {n}
                          </button>
                        ))}
                      </div>
                    </div>

                    <div className="space-y-1.5">
                      <div className="text-xs font-bold text-white">Bandwidth Cap</div>
                      <div className="grid grid-cols-4 gap-1.5">
                        {[0, 5, 10, 20].map((cap) => (
                          <button
                            key={cap}
                            type="button"
                            onClick={() => onUpdateSettings({ bandwidthCapMbps: cap })}
                            className={`rounded-lg border py-1.5 text-[11px] font-bold text-white cursor-pointer ${
                              settings.bandwidthCapMbps === cap
                                ? ''
                                : 'border-white/10 bg-white/5 hover:bg-white/15'
                            }`}
                            style={
                              settings.bandwidthCapMbps === cap
                                ? {
                                    backgroundColor: 'var(--at-accent)',
                                    borderColor: 'var(--at-accent)',
                                  }
                                : undefined
                            }
                          >
                            {cap === 0 ? 'Max' : `${cap} MB/s`}
                          </button>
                        ))}
                      </div>
                    </div>
                  </div>
                )}

                <SettingToggleRow
                  title="Clipboard Link Watcher"
                  description="When focusing the window, checks for a copied YouTube URL and shows a quick Play / Queue / Download toast (browser permission required)."
                  badge={settings.clipboardWatcherEnabled ? 'On' : 'Off'}
                  checked={settings.clipboardWatcherEnabled}
                  onToggle={() =>
                    onUpdateSettings({
                      clipboardWatcherEnabled: !settings.clipboardWatcherEnabled,
                    })
                  }
                />

                <SettingToggleRow
                  title="Right-Click Card Context Menu"
                  description="Enables quick actions when right-clicking any video card: Play in PiP, Queue, Watch Later, Mute Channel, Copy Link, and Download."
                  badge={settings.contextMenuEnabled ? 'On' : 'Off'}
                  checked={settings.contextMenuEnabled}
                  onToggle={() =>
                    onUpdateSettings({ contextMenuEnabled: !settings.contextMenuEnabled })
                  }
                />

                <SettingToggleRow
                  title="Command Palette (Ctrl+K)"
                  description="Press Ctrl+K anywhere to jump between views, search YouTube, switch themes/EQ, or toggle Hide Watched."
                  badge={settings.commandPaletteEnabled ? 'On' : 'Off'}
                  checked={settings.commandPaletteEnabled}
                  onToggle={() =>
                    onUpdateSettings({ commandPaletteEnabled: !settings.commandPaletteEnabled })
                  }
                />

                <SettingToggleRow
                  title="GitHub Release Update Checker"
                  description="Checks GitHub Releases for a newer WinTube build and shows whether an update is ready."
                  badge={settings.updateCheckerEnabled ? 'On' : 'Off'}
                  checked={settings.updateCheckerEnabled}
                  onToggle={() =>
                    onUpdateSettings({ updateCheckerEnabled: !settings.updateCheckerEnabled })
                  }
                />

                {settings.updateCheckerEnabled && (
                  <div className="glass-panel rounded-2xl p-4 space-y-3">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div>
                        <div className="text-xs font-bold text-white">
                          Current version: v{updateState.currentVersion}
                        </div>
                        {updateState.message && (
                          <p className="text-[11px] text-slate-400">{updateState.message}</p>
                        )}
                      </div>
                      <button
                        type="button"
                        onClick={onCheckUpdates}
                        disabled={updateState.status === 'checking'}
                        className="inline-flex items-center gap-1.5 rounded-xl border border-white/20 bg-white/10 px-3.5 py-2 text-xs font-semibold text-white hover:bg-white/20 disabled:opacity-50 cursor-pointer"
                      >
                        <RefreshCw
                          className={`h-3.5 w-3.5 ${
                            updateState.status === 'checking' ? 'animate-spin' : ''
                          }`}
                        />
                        <span>
                          {updateState.status === 'checking' ? 'Checking…' : 'Check for Updates'}
                        </span>
                      </button>
                    </div>
                    <input
                      type="text"
                      value={settings.updateRepo}
                      onChange={(e) => onUpdateSettings({ updateRepo: e.target.value })}
                      placeholder="GitHub repository (e.g. owner/WinTube)"
                      className="glass-panel w-full rounded-xl px-3 py-2 font-mono text-xs text-white placeholder:text-slate-400 focus:outline-none"
                    />
                  </div>
                )}
              </div>
            </section>
          )}
        </div>
      </div>
    </div>
  );
}
