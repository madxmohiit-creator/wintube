import { X } from 'lucide-react';

interface ShortcutsModalProps {
  onClose: () => void;
}

const SHORTCUTS = [
  { keys: 'Space / K', action: 'Play or pause video' },
  { keys: 'J / L', action: 'Seek backward or forward 10 seconds' },
  { keys: 'M', action: 'Mute or unmute audio' },
  { keys: 'P', action: 'Toggle Picture-in-Picture' },
  { keys: '/', action: 'Focus Search' },
  { keys: '1 – 5', action: 'Switch Home, Search, Playlists, Downloads, Settings' },
  { keys: 'Esc', action: 'Close player or modal' },
  { keys: '?', action: 'Show or hide shortcuts' },
];

export function ShortcutsModal({ onClose }: ShortcutsModalProps) {
  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/70 p-4 backdrop-blur-sm"
      onClick={onClose}
    >
      <div
        className="glass-panel w-full max-w-md rounded-3xl p-6 shadow-2xl space-y-4"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-center justify-between border-b border-white/10 pb-3">
          <h2 className="font-display text-base font-bold text-white">Keyboard Shortcuts</h2>
          <button
            type="button"
            onClick={onClose}
            className="rounded-lg p-1.5 text-slate-400 hover:bg-white/10 hover:text-white cursor-pointer"
            aria-label="Close shortcuts"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <div className="divide-y divide-white/5">
          {SHORTCUTS.map((s) => (
            <div key={s.keys} className="flex items-center justify-between py-2.5 text-xs">
              <span className="text-slate-300">{s.action}</span>
              <kbd className="rounded-lg border border-white/15 bg-white/5 px-2 py-0.5 font-mono text-[11px] text-white">
                {s.keys}
              </kbd>
            </div>
          ))}
        </div>
      </div>
    </div>
  );
}
