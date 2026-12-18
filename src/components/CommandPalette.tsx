import { useEffect, useMemo, useRef, useState } from 'react';
import {
  Clipboard,
  Download,
  EyeOff,
  Home,
  ListVideo,
  Moon,
  Palette,
  Search,
  Settings,
  Sliders,
  X,
} from 'lucide-react';
import { THEME_PRESETS } from '../data/themes';
import type { AppView, ThemePresetId } from '../types';

const EQ_LABELS = ['Flat', 'Bass Boost', 'Vocal', 'Cinema', 'Night'];

interface CommandPaletteProps {
  activeView: AppView;
  hideWatchedEnabled: boolean;
  currentThemeId: ThemePresetId;
  eqPreset: number;
  sleepTimerLabel: string;
  onClose: () => void;
  onSelectView: (view: AppView) => void;
  onSearchQuery: (query: string) => void;
  onPasteUrl: () => void;
  onToggleHideWatched: () => void;
  onSelectTheme: (id: ThemePresetId) => void;
  onSelectEq: (idx: number) => void;
  onCycleSleepTimer: () => void;
  onOpenShortcuts: () => void;
}

interface PaletteAction {
  id: string;
  group: string;
  label: string;
  hint?: string;
  icon: typeof Home;
  run: () => void;
}

export function CommandPalette({
  activeView,
  hideWatchedEnabled,
  currentThemeId,
  eqPreset,
  sleepTimerLabel,
  onClose,
  onSelectView,
  onSearchQuery,
  onPasteUrl,
  onToggleHideWatched,
  onSelectTheme,
  onSelectEq,
  onCycleSleepTimer,
  onOpenShortcuts,
}: CommandPaletteProps) {
  const [query, setQuery] = useState('');
  const [selectedIndex, setSelectedIndex] = useState(0);
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    inputRef.current?.focus();
  }, []);

  const actions = useMemo<PaletteAction[]>(() => {
    const base: PaletteAction[] = [
      { id: 'nav-home', group: 'Navigate', label: 'Go to Home', hint: activeView === 'home' ? 'Active' : '1', icon: Home, run: () => onSelectView('home') },
      { id: 'nav-search', group: 'Navigate', label: 'Go to Search', hint: activeView === 'search' ? 'Active' : '2', icon: Search, run: () => onSelectView('search') },
      { id: 'nav-playlists', group: 'Navigate', label: 'Go to Playlists', hint: activeView === 'playlists' ? 'Active' : '3', icon: ListVideo, run: () => onSelectView('playlists') },
      { id: 'nav-downloads', group: 'Navigate', label: 'Go to Downloads', hint: activeView === 'downloads' ? 'Active' : '4', icon: Download, run: () => onSelectView('downloads') },
      { id: 'nav-settings', group: 'Navigate', label: 'Go to Settings', hint: activeView === 'settings' ? 'Active' : '5', icon: Settings, run: () => onSelectView('settings') },
      { id: 'act-paste', group: 'Quick Actions', label: 'Open YouTube URL from Clipboard', hint: 'Ctrl+V', icon: Clipboard, run: onPasteUrl },
      { id: 'act-hide-watched', group: 'Quick Actions', label: hideWatchedEnabled ? 'Show Watched Videos in Feeds' : 'Hide Watched Videos in Feeds', hint: hideWatchedEnabled ? 'On' : 'Off', icon: EyeOff, run: onToggleHideWatched },
      { id: 'act-sleep', group: 'Quick Actions', label: 'Cycle Sleep Timer', hint: sleepTimerLabel || 'Off', icon: Moon, run: onCycleSleepTimer },
      { id: 'act-shortcuts', group: 'Quick Actions', label: 'Show Keyboard Shortcuts', hint: '?', icon: Settings, run: onOpenShortcuts },
      ...THEME_PRESETS.map((t) => ({
        id: `theme-${t.id}`,
        group: 'Themes',
        label: `Theme: ${t.name}`,
        hint: currentThemeId === t.id ? 'Active' : undefined,
        icon: Palette,
        run: () => onSelectTheme(t.id),
      })),
      ...EQ_LABELS.map((name, idx) => ({
        id: `eq-${idx}`,
        group: 'Audio EQ',
        label: `EQ Preset: ${name}`,
        hint: eqPreset === idx ? 'Active' : undefined,
        icon: Sliders,
        run: () => onSelectEq(idx),
      })),
    ];

    const trimmed = query.trim();
    if (!trimmed) return base;

    const lower = trimmed.toLowerCase();
    const matched = base.filter(
      (a) =>
        a.label.toLowerCase().includes(lower) ||
        a.group.toLowerCase().includes(lower)
    );

    return [
      {
        id: 'direct-search',
        group: 'YouTube',
        label: `Search YouTube for "${trimmed}"`,
        hint: 'Enter',
        icon: Search,
        run: () => onSearchQuery(trimmed),
      },
      ...matched,
    ];
  }, [
    activeView,
    hideWatchedEnabled,
    currentThemeId,
    eqPreset,
    sleepTimerLabel,
    query,
    onSelectView,
    onSearchQuery,
    onPasteUrl,
    onToggleHideWatched,
    onSelectTheme,
    onSelectEq,
    onCycleSleepTimer,
    onOpenShortcuts,
  ]);

  useEffect(() => {
    setSelectedIndex(0);
  }, [query]);

  const execute = (action: PaletteAction | undefined) => {
    if (!action) return;
    onClose();
    action.run();
  };

  return (
    <div
      className="fixed inset-0 z-50 flex items-start justify-center bg-black/65 px-4 pt-[14vh] backdrop-blur-sm"
      onClick={onClose}
    >
      <div
        role="dialog"
        aria-label="Command palette"
        onClick={(e) => e.stopPropagation()}
        onKeyDown={(e) => {
          if (e.key === 'Escape') {
            e.preventDefault();
            onClose();
          } else if (e.key === 'ArrowDown') {
            e.preventDefault();
            setSelectedIndex((i) => Math.min(actions.length - 1, i + 1));
          } else if (e.key === 'ArrowUp') {
            e.preventDefault();
            setSelectedIndex((i) => Math.max(0, i - 1));
          } else if (e.key === 'Enter') {
            e.preventDefault();
            execute(actions[selectedIndex]);
          }
        }}
        className="w-full max-w-lg overflow-hidden rounded-3xl border border-white/15 bg-[#0c111cf5] shadow-[0_28px_72px_rgba(0,0,0,0.85)] backdrop-blur-2xl"
      >
        <div className="flex items-center gap-3 border-b border-white/10 px-4 py-3.5">
          <Search className="h-4 w-4 shrink-0 text-slate-400" />
          <input
            ref={inputRef}
            type="text"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="Jump to view, switch theme/EQ, or search YouTube…"
            className="flex-1 bg-transparent text-sm text-white placeholder:text-slate-400 focus:outline-none"
          />
          <button
            type="button"
            onClick={onClose}
            className="rounded-lg p-1 text-slate-400 hover:bg-white/10 hover:text-white cursor-pointer"
            aria-label="Close command palette"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <div className="max-h-[340px] overflow-y-auto rail-scroll p-2 space-y-0.5">
          {actions.map((action, idx) => {
            const Icon = action.icon;
            const active = idx === selectedIndex;
            return (
              <button
                key={action.id}
                type="button"
                onMouseEnter={() => setSelectedIndex(idx)}
                onClick={() => execute(action)}
                className={`flex w-full items-center justify-between gap-3 rounded-xl px-3 py-2.5 text-left text-xs transition-colors cursor-pointer ${
                  active ? 'text-white' : 'text-slate-300 hover:bg-white/5'
                }`}
                style={active ? { backgroundColor: 'var(--at-accent-soft)' } : undefined}
              >
                <div className="flex items-center gap-2.5 min-w-0">
                  <Icon
                    className="h-3.5 w-3.5 shrink-0"
                    style={active ? { color: 'var(--at-accent-text)' } : undefined}
                  />
                  <span className="truncate font-medium">{action.label}</span>
                </div>
                <div className="flex items-center gap-2 shrink-0">
                  <span className="text-[10px] text-slate-500">{action.group}</span>
                  {action.hint && (
                    <kbd className="rounded border border-white/15 bg-white/5 px-1.5 py-0.5 font-mono text-[10px] text-slate-200">
                      {action.hint}
                    </kbd>
                  )}
                </div>
              </button>
            );
          })}
        </div>
      </div>
    </div>
  );
}
