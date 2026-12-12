import { AnimatePresence, motion } from 'motion/react';
import {
  Download,
  Home,
  Keyboard,
  ListVideo,
  Search,
  Settings,
  Wifi,
  WifiOff,
} from 'lucide-react';
import type { AppView } from '../types';

interface FloatingDockProps {
  activeView: AppView;
  onSelectView: (view: AppView) => void;
  offlineMode: boolean;
  onToggleOffline: () => void;
  activeDownloadCount: number;
  onOpenShortcuts: () => void;
  folded: boolean;
  onUnfold: () => void;
}

const DOCK_ITEMS: Array<{
  id: AppView;
  label: string;
  shortcut: string;
  icon: typeof Home;
}> = [
  { id: 'home', label: 'Home', shortcut: '1', icon: Home },
  { id: 'search', label: 'Search', shortcut: '2', icon: Search },
  { id: 'playlists', label: 'Playlists', shortcut: '3', icon: ListVideo },
  { id: 'downloads', label: 'Downloads', shortcut: '4', icon: Download },
  { id: 'settings', label: 'Settings', shortcut: '5', icon: Settings },
];

export function FloatingDock({
  activeView,
  onSelectView,
  offlineMode,
  onToggleOffline,
  activeDownloadCount,
  onOpenShortcuts,
  folded,
  onUnfold,
}: FloatingDockProps) {
  const activeItem = DOCK_ITEMS.find((item) => item.id === activeView) ?? DOCK_ITEMS[0];
  const isOfflinePrimary = offlineMode && activeView === 'home';
  const FoldedIcon = isOfflinePrimary ? WifiOff : activeItem.icon;
  const foldedLabel = isOfflinePrimary ? 'Offline' : activeItem.label;

  return (
    <div className="fixed bottom-4 left-1/2 z-40 -translate-x-1/2 max-w-[96vw]">
      <motion.nav
        layout
        transition={{ type: 'spring', stiffness: 440, damping: 34 }}
        aria-label="Floating navigation"
        className={`glass-dock flex items-center overflow-hidden ${
          folded
            ? 'h-14 w-14 justify-center rounded-full p-0'
            : 'gap-1 rounded-[26px] px-2 py-1.5'
        }`}
        style={
          folded
            ? {
                borderColor: isOfflinePrimary
                  ? 'rgba(245, 158, 11, 0.55)'
                  : 'var(--at-accent)',
              }
            : undefined
        }
      >
        <AnimatePresence mode="wait" initial={false}>
          {folded ? (
            <motion.button
              key={`folded-${foldedLabel}`}
              type="button"
              initial={{ scale: 0.72, opacity: 0 }}
              animate={{ scale: 1, opacity: 1 }}
              exit={{ scale: 0.72, opacity: 0 }}
              transition={{ duration: 0.16 }}
              onClick={onUnfold}
              className="flex h-14 w-14 items-center justify-center rounded-full cursor-pointer transition-transform hover:scale-105 active:scale-95 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-white/60"
              title={`${foldedLabel} — tap to expand navigation`}
              aria-label={`Expand navigation (${foldedLabel})`}
            >
              <FoldedIcon
                className="h-5 w-5"
                style={{
                  color: isOfflinePrimary ? '#fbbf24' : 'var(--at-accent-text)',
                }}
              />
            </motion.button>
          ) : (
            <motion.div
              key="expanded-dock"
              initial={{ opacity: 0, scale: 0.94 }}
              animate={{ opacity: 1, scale: 1 }}
              exit={{ opacity: 0, scale: 0.94 }}
              transition={{ duration: 0.16 }}
              className="flex items-center gap-1"
            >
              {DOCK_ITEMS.map((item) => {
                const Icon = item.icon;
                const isActive =
                  activeView === item.id && !(item.id === 'home' && offlineMode);
                return (
                  <button
                    key={item.id}
                    type="button"
                    onClick={() => onSelectView(item.id)}
                    className={`relative flex items-center gap-2 rounded-[20px] px-3.5 py-2 text-xs font-medium transition-colors duration-150 whitespace-nowrap shrink-0 cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-white/60 ${
                      isActive ? 'text-white' : 'text-slate-400 hover:text-slate-100'
                    }`}
                    title={`${item.label} (${item.shortcut})`}
                  >
                    {isActive && (
                      <motion.span
                        layoutId="wintube-dock-pill"
                        transition={{ type: 'spring', stiffness: 460, damping: 34 }}
                        className="absolute inset-0 -z-10 rounded-[20px] border border-white/15"
                        style={{ backgroundColor: 'var(--at-accent-soft)' }}
                      />
                    )}
                    <Icon
                      className="h-4 w-4 shrink-0"
                      style={isActive ? { color: 'var(--at-accent-text)' } : undefined}
                    />
                    <span className="hidden sm:inline">{item.label}</span>
                    {item.id === 'downloads' && activeDownloadCount > 0 && (
                      <span className="font-mono text-[11px] tabular-nums text-white/90">
                        ({activeDownloadCount})
                      </span>
                    )}
                  </button>
                );
              })}

              <div className="mx-1 h-5 w-px bg-white/10 shrink-0" aria-hidden="true" />

              <button
                type="button"
                onClick={onToggleOffline}
                className={`flex items-center gap-1.5 rounded-[20px] px-3 py-2 text-xs font-medium transition-colors duration-150 whitespace-nowrap shrink-0 cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-white/60 ${
                  offlineMode
                    ? 'bg-amber-500/20 text-amber-300 border border-amber-400/40'
                    : 'text-slate-400 hover:text-slate-100 hover:bg-white/5'
                }`}
                title="Toggle offline viewing mode"
              >
                {offlineMode ? (
                  <WifiOff className="h-3.5 w-3.5" />
                ) : (
                  <Wifi className="h-3.5 w-3.5" />
                )}
                <span className="hidden md:inline">
                  {offlineMode ? 'Offline' : 'Online'}
                </span>
              </button>

              <button
                type="button"
                onClick={onOpenShortcuts}
                className="hidden sm:flex items-center justify-center rounded-[20px] p-2 text-slate-400 hover:text-white hover:bg-white/5 transition-colors duration-150 shrink-0 cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-white/60"
                title="Keyboard shortcuts (?)"
                aria-label="Keyboard shortcuts"
              >
                <Keyboard className="h-4 w-4" />
              </button>
            </motion.div>
          )}
        </AnimatePresence>
      </motion.nav>
    </div>
  );
}
