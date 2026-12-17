import { useRef, useState } from 'react';
import { AnimatePresence, motion } from 'motion/react';
import { Download, Home, ListVideo, Search, Settings } from 'lucide-react';
import type { AppView } from '../types';

interface FloatingDockProps {
  activeView: AppView;
  onSelectView: (view: AppView) => void;
  activeDownloadCount: number;
  dockWidth: number;
  dockHeight: number;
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
  activeDownloadCount,
  dockWidth,
  dockHeight,
  folded,
  onUnfold,
}: FloatingDockProps) {
  const activeItem = DOCK_ITEMS.find((item) => item.id === activeView) ?? DOCK_ITEMS[0];
  const FoldedIcon = activeItem.icon;
  const foldedLabel = activeItem.label;

  const clampedWidth = Math.max(440, Math.min(960, dockWidth));
  const clampedHeight = Math.max(44, Math.min(84, dockHeight));
  const iconPx = Math.max(14, Math.min(20, Math.round(clampedHeight * 0.28)));
  const foldedIconPx = Math.max(18, Math.min(28, Math.round(clampedHeight * 0.38)));
  const labelTextClass =
    clampedWidth < 520 ? 'text-[11px]' : clampedWidth >= 780 ? 'text-sm' : 'text-[13px]';

  // Telegram X / iOS Liquid-Glass Hold -> Slide -> Release across dock tabs (both folded & expanded)
  const navRef = useRef<HTMLElement>(null);
  const tabsTrackRef = useRef<HTMLDivElement>(null);
  const tabButtonRefs = useRef<Array<HTMLButtonElement | null>>([]);
  const pointerDownXRef = useRef<number | null>(null);
  const startedFromFoldedRef = useRef(false);
  const didSlideRef = useRef(false);
  const [slidePreviewId, setSlidePreviewId] = useState<AppView | null>(null);

  const pickTabAtClientX = (clientX: number): AppView | null => {
    for (let i = 0; i < DOCK_ITEMS.length; i++) {
      const btn = tabButtonRefs.current[i];
      if (!btn) continue;
      const rect = btn.getBoundingClientRect();
      if (clientX >= rect.left && clientX <= rect.right) {
        return DOCK_ITEMS[i].id;
      }
    }
    const track = tabsTrackRef.current;
    if (track) {
      const rect = track.getBoundingClientRect();
      if (rect.width > 10) {
        const ratio = Math.min(1, Math.max(0, (clientX - rect.left) / rect.width));
        const idx = Math.min(DOCK_ITEMS.length - 1, Math.floor(ratio * DOCK_ITEMS.length));
        return DOCK_ITEMS[idx].id;
      }
    }
    return null;
  };

  const highlightedView: AppView = slidePreviewId ?? activeView;

  return (
    <div className="fixed bottom-4 left-1/2 z-40 -translate-x-1/2 max-w-[96vw]">
      <motion.nav
        ref={navRef}
        layout
        transition={{ type: 'spring', stiffness: 320, damping: 32 }}
        aria-label="Floating navigation"
        onPointerMove={(e) => {
          if (!startedFromFoldedRef.current || pointerDownXRef.current === null) return;
          if (Math.abs(e.clientX - pointerDownXRef.current) > 8) {
            didSlideRef.current = true;
          }
          const hit = pickTabAtClientX(e.clientX);
          if (hit && hit !== slidePreviewId) {
            setSlidePreviewId(hit);
          }
        }}
        onPointerUp={(e) => {
          if (!startedFromFoldedRef.current) return;
          if (e.currentTarget.hasPointerCapture(e.pointerId)) {
            e.currentTarget.releasePointerCapture(e.pointerId);
          }
          const target = didSlideRef.current
            ? slidePreviewId ?? pickTabAtClientX(e.clientX)
            : null;
          startedFromFoldedRef.current = false;
          pointerDownXRef.current = null;
          didSlideRef.current = false;
          setSlidePreviewId(null);
          if (target) {
            onSelectView(target);
          }
        }}
        onPointerCancel={() => {
          if (!startedFromFoldedRef.current) return;
          startedFromFoldedRef.current = false;
          pointerDownXRef.current = null;
          didSlideRef.current = false;
          setSlidePreviewId(null);
        }}
        className="glass-dock flex items-center overflow-hidden touch-none select-none"
        style={{
          width: folded ? `${clampedHeight}px` : `min(${clampedWidth}px, 95vw)`,
          height: `${clampedHeight}px`,
          borderRadius: `${clampedHeight / 2}px`,
          padding: folded ? 0 : '7px 8px',
          borderColor: folded ? 'var(--at-accent)' : undefined,
        }}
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
              onPointerDown={(e) => {
                if (e.button !== 0) return;
                e.preventDefault();
                startedFromFoldedRef.current = true;
                pointerDownXRef.current = e.clientX;
                didSlideRef.current = false;
                try {
                  navRef.current?.setPointerCapture(e.pointerId);
                } catch {
                  // ignore
                }
                onUnfold();
              }}
              onClick={() => {
                if (!startedFromFoldedRef.current) onUnfold();
              }}
              className="flex h-full w-full items-center justify-center rounded-full cursor-pointer transition-transform hover:scale-105 active:scale-95 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-white/60"
              title={`${foldedLabel} — hold & slide to switch tab, or tap to expand`}
              aria-label={`Hold and slide to navigate (${foldedLabel})`}
            >
              <FoldedIcon
                style={{ width: foldedIconPx, height: foldedIconPx, color: 'var(--at-accent-text)' }}
              />
            </motion.button>
          ) : (
            <motion.div
              key="expanded-dock"
              initial={{ opacity: 0, scale: 0.96 }}
              animate={{ opacity: 1, scale: 1 }}
              exit={{ opacity: 0, scale: 0.96 }}
              transition={{ duration: 0.16 }}
              className="flex h-full w-full items-center select-none"
            >
              {/* 5 Equal-Width Slide-to-Select Interactive Tab Slots */}
              <div
                ref={tabsTrackRef}
                onPointerDown={(e) => {
                  if (e.button !== 0) return;
                  pointerDownXRef.current = e.clientX;
                  didSlideRef.current = false;
                  try {
                    e.currentTarget.setPointerCapture(e.pointerId);
                  } catch {
                    // ignore
                  }
                  const hit = pickTabAtClientX(e.clientX);
                  if (hit) setSlidePreviewId(hit);
                }}
                onPointerMove={(e) => {
                  if (startedFromFoldedRef.current || pointerDownXRef.current === null) return;
                  if (Math.abs(e.clientX - pointerDownXRef.current) > 8) {
                    didSlideRef.current = true;
                  }
                  const hit = pickTabAtClientX(e.clientX);
                  if (hit && hit !== slidePreviewId) {
                    setSlidePreviewId(hit);
                  }
                }}
                onPointerUp={(e) => {
                  if (startedFromFoldedRef.current) return;
                  if (e.currentTarget.hasPointerCapture(e.pointerId)) {
                    e.currentTarget.releasePointerCapture(e.pointerId);
                  }
                  const target = slidePreviewId ?? pickTabAtClientX(e.clientX);
                  pointerDownXRef.current = null;
                  setSlidePreviewId(null);
                  if (target) {
                    onSelectView(target);
                  }
                }}
                onPointerCancel={() => {
                  if (startedFromFoldedRef.current) return;
                  pointerDownXRef.current = null;
                  didSlideRef.current = false;
                  setSlidePreviewId(null);
                }}
                className="grid h-full w-full grid-cols-5 items-center touch-none"
                title="Tap or hold & slide across tabs"
              >
                {DOCK_ITEMS.map((item, idx) => {
                  const Icon = item.icon;
                  const isActive = highlightedView === item.id;
                  const isSlidingHere = slidePreviewId === item.id;
                  const dlLabel =
                    activeDownloadCount > 0
                      ? clampedWidth < 520
                        ? `DL (${activeDownloadCount})`
                        : `Downloads (${activeDownloadCount})`
                      : clampedWidth < 480
                        ? 'DL'
                        : 'Downloads';

                  return (
                    <button
                      key={item.id}
                      ref={(el) => {
                        tabButtonRefs.current[idx] = el;
                      }}
                      type="button"
                      onClick={(e) => {
                        if (didSlideRef.current) {
                          e.preventDefault();
                          didSlideRef.current = false;
                          return;
                        }
                        onSelectView(item.id);
                      }}
                      className={`relative flex h-full w-full items-center justify-center gap-1.5 rounded-full px-2 font-medium transition-colors duration-150 whitespace-nowrap cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-white/60 ${labelTextClass} ${
                        isActive ? 'text-white font-semibold' : 'text-slate-400 hover:text-slate-100'
                      }`}
                      title={`${item.label} (${item.shortcut}) — hold & slide across dock`}
                    >
                      {isActive && (
                        <motion.span
                          layoutId="wintube-dock-pill"
                          animate={{ scale: isSlidingHere ? 1.04 : 1 }}
                          transition={{ type: 'spring', stiffness: 450, damping: 32 }}
                          className="absolute inset-0 -z-10 rounded-full border"
                          style={{
                            backgroundColor: 'var(--at-accent-soft)',
                            borderColor: isSlidingHere ? 'rgba(255,255,255,0.45)' : 'var(--at-accent)',
                            boxShadow: isSlidingHere
                              ? '0 4px 18px -2px rgba(0,0,0,0.45), inset 0 1px 0 rgba(255,255,255,0.28)'
                              : 'inset 0 1px 0 rgba(255,255,255,0.14)',
                          }}
                        />
                      )}
                      <Icon
                        className="shrink-0"
                        style={{
                          width: iconPx,
                          height: iconPx,
                          color: isActive ? 'var(--at-accent-text)' : undefined,
                        }}
                      />
                      <span className="hidden sm:inline truncate">
                        {item.id === 'downloads' ? dlLabel : item.label}
                      </span>
                    </button>
                  );
                })}
              </div>
            </motion.div>
          )}
        </AnimatePresence>
      </motion.nav>
    </div>
  );
}
