import { useCallback, useEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { AnimatePresence, motion } from 'motion/react';
import { Download, Music2 } from 'lucide-react';
import type { VideoItem } from '../types';

export interface RadialQualityOption {
  id: string;
  shortLabel: string;
  subLabel: string;
  fullLabel: string;
  mbPerMin: number;
  isAudio?: boolean;
}

// 6 GTA-style radial wheel wedges (clockwise starting from 12 o'clock)
// Index 0: Top (1080p), 1: Top-Right (4K), 2: Bottom-Right (720p),
// Index 3: Bottom (480p), 4: Bottom-Left (360p), 5: Top-Left (Audio)
export const GTA_WHEEL_OPTIONS: RadialQualityOption[] = [
  { id: '1080p', shortLabel: '1080p', subLabel: 'Full HD', fullLabel: '1080p Full HD', mbPerMin: 21 },
  { id: '2160p', shortLabel: '4K', subLabel: 'Ultra HD', fullLabel: '4K Ultra HD', mbPerMin: 52 },
  { id: '720p', shortLabel: '720p', subLabel: 'HD', fullLabel: '720p HD', mbPerMin: 11.5 },
  { id: '480p', shortLabel: '480p', subLabel: 'Standard', fullLabel: '480p Standard', mbPerMin: 5.8 },
  { id: '360p', shortLabel: '360p', subLabel: 'Saver', fullLabel: '360p Data Saver', mbPerMin: 3.4 },
  { id: 'Audio', shortLabel: 'Audio', subLabel: 'OPUS', fullLabel: 'Audio Only', mbPerMin: 1.2, isAudio: true },
];

const WHEEL_SIZE = 256;
const HALF = WHEEL_SIZE / 2; // 128
const OUTER_R = 120;
const INNER_R = 47;
const LABEL_R = 84;
const DEAD_ZONE_R = 24;
const MAX_ACTIVE_R = 210;
const GAP_DEG = 3.2;

function polarToXY(cx: number, cy: number, radius: number, angleDeg: number) {
  const rad = (angleDeg * Math.PI) / 180;
  return {
    x: cx + radius * Math.cos(rad),
    y: cy + radius * Math.sin(rad),
  };
}

function describeWedgePath(index: number, expanded: boolean): string {
  const centerDeg = -90 + index * 60;
  const startDeg = centerDeg - 30 + GAP_DEG / 2;
  const endDeg = centerDeg + 30 - GAP_DEG / 2;
  const rOut = expanded ? OUTER_R + 5 : OUTER_R;
  const rIn = INNER_R;

  const p1 = polarToXY(HALF, HALF, rOut, startDeg);
  const p2 = polarToXY(HALF, HALF, rOut, endDeg);
  const p3 = polarToXY(HALF, HALF, rIn, endDeg);
  const p4 = polarToXY(HALF, HALF, rIn, startDeg);

  return [
    `M ${p1.x.toFixed(2)} ${p1.y.toFixed(2)}`,
    `A ${rOut} ${rOut} 0 0 1 ${p2.x.toFixed(2)} ${p2.y.toFixed(2)}`,
    `L ${p3.x.toFixed(2)} ${p3.y.toFixed(2)}`,
    `A ${rIn} ${rIn} 0 0 0 ${p4.x.toFixed(2)} ${p4.y.toFixed(2)}`,
    'Z',
  ].join(' ');
}

function describeOuterArcPath(index: number): string {
  const centerDeg = -90 + index * 60;
  const startDeg = centerDeg - 30 + GAP_DEG / 2;
  const endDeg = centerDeg + 30 - GAP_DEG / 2;
  const rArc = OUTER_R + 5;
  const p1 = polarToXY(HALF, HALF, rArc, startDeg);
  const p2 = polarToXY(HALF, HALF, rArc, endDeg);
  return `M ${p1.x.toFixed(2)} ${p1.y.toFixed(2)} A ${rArc} ${rArc} 0 0 1 ${p2.x.toFixed(2)} ${p2.y.toFixed(2)}`;
}

interface HoldSlideDownloadButtonProps {
  video: VideoItem;
  onSelectQuality: (video: VideoItem, quality: string) => void;
  variant?: 'icon' | 'button';
  label?: string;
  className?: string;
  title?: string;
}

interface WheelAnchor {
  centerX: number;
  centerY: number;
}

export function HoldSlideDownloadButton({
  video,
  onSelectQuality,
  variant = 'icon',
  label = 'Download',
  className = '',
  title = 'Hold & flick in a direction to pick quality',
}: HoldSlideDownloadButtonProps) {
  const buttonRef = useRef<HTMLButtonElement>(null);
  const wheelRef = useRef<HTMLDivElement>(null);

  const [open, setOpen] = useState(false);
  const [holding, setHolding] = useState(false);
  const [anchor, setAnchor] = useState<WheelAnchor | null>(null);
  const [hoveredIdx, setHoveredIdx] = useState<number | null>(null);

  const downPosRef = useRef<{ x: number; y: number; time: number } | null>(null);
  const didMoveRef = useRef(false);
  const hoveredIdxRef = useRef<number | null>(null);
  const anchorRef = useRef<WheelAnchor | null>(null);

  const durationMins = Math.max(1.5, (video.durationSeconds || 300) / 60);
  const formatEstMb = (mbPerMin: number) => `~${Math.max(4, Math.round(durationMins * mbPerMin))} MB`;

  const closeWheel = useCallback(() => {
    setOpen(false);
    setHolding(false);
    setHoveredIdx(null);
    hoveredIdxRef.current = null;
    downPosRef.current = null;
    didMoveRef.current = false;
  }, []);

  const computeAnchor = useCallback((): WheelAnchor | null => {
    const btn = buttonRef.current;
    if (!btn) return null;
    const r = btn.getBoundingClientRect();
    const pad = HALF + 14;
    const rawCx = r.left + r.width / 2;
    const rawCy = r.top + r.height / 2;
    const centerX = Math.max(pad, Math.min(window.innerWidth - pad, rawCx));
    const centerY = Math.max(pad, Math.min(window.innerHeight - pad, rawCy));
    return { centerX, centerY };
  }, []);

  const hitTestSector = useCallback((clientX: number, clientY: number): number | null => {
    const pos = anchorRef.current;
    if (!pos) return null;
    const dx = clientX - pos.centerX;
    const dy = clientY - pos.centerY;
    const dist = Math.hypot(dx, dy);

    if (dist < DEAD_ZONE_R || dist > MAX_ACTIVE_R) {
      return null;
    }

    // Angle in degrees where 0° = 12 o'clock (top), increasing clockwise 0..360
    const deg = ((Math.atan2(dy, dx) * 180) / Math.PI + 90 + 360) % 360;
    const idx = Math.floor(((deg + 30) % 360) / 60);
    return Math.min(GTA_WHEEL_OPTIONS.length - 1, Math.max(0, idx));
  }, []);

  // Dismiss tap-opened wheel on outside click, Escape, or scroll
  useEffect(() => {
    if (!open || holding) return;

    const onOutsidePointer = (e: PointerEvent) => {
      const target = e.target as Node | null;
      if (
        (wheelRef.current && target && wheelRef.current.contains(target)) ||
        (buttonRef.current && target && buttonRef.current.contains(target))
      ) {
        return;
      }
      closeWheel();
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') closeWheel();
    };
    const onScroll = () => closeWheel();

    window.addEventListener('pointerdown', onOutsidePointer, true);
    window.addEventListener('keydown', onKeyDown);
    window.addEventListener('scroll', onScroll, { passive: true });
    return () => {
      window.removeEventListener('pointerdown', onOutsidePointer, true);
      window.removeEventListener('keydown', onKeyDown);
      window.removeEventListener('scroll', onScroll);
    };
  }, [open, holding, closeWheel]);

  const activeOption = hoveredIdx !== null ? GTA_WHEEL_OPTIONS[hoveredIdx] : null;
  const activePointerAngle = hoveredIdx !== null ? hoveredIdx * 60 : null;

  return (
    <>
      <button
        ref={buttonRef}
        type="button"
        title={title}
        aria-label={title}
        aria-haspopup="menu"
        aria-expanded={open}
        onClick={(e) => {
          e.stopPropagation();
        }}
        onPointerDown={(e) => {
          if (e.button !== 0) return;
          e.stopPropagation();
          e.preventDefault();

          const pos = computeAnchor();
          if (!pos) return;

          anchorRef.current = pos;
          setAnchor(pos);
          setOpen(true);
          setHolding(true);
          setHoveredIdx(null);
          hoveredIdxRef.current = null;
          downPosRef.current = { x: e.clientX, y: e.clientY, time: Date.now() };
          didMoveRef.current = false;

          try {
            e.currentTarget.setPointerCapture(e.pointerId);
          } catch {
            // ignore synthetic events
          }
        }}
        onPointerMove={(e) => {
          if (!holding || !downPosRef.current) return;
          e.stopPropagation();
          const dx = e.clientX - downPosRef.current.x;
          const dy = e.clientY - downPosRef.current.y;
          if (Math.hypot(dx, dy) > 8) {
            didMoveRef.current = true;
          }
          const idx = hitTestSector(e.clientX, e.clientY);
          if (idx !== hoveredIdxRef.current) {
            hoveredIdxRef.current = idx;
            setHoveredIdx(idx);
          }
        }}
        onPointerUp={(e) => {
          if (!holding) return;
          e.stopPropagation();
          if (e.currentTarget.hasPointerCapture(e.pointerId)) {
            e.currentTarget.releasePointerCapture(e.pointerId);
          }

          const finalIdx = hitTestSector(e.clientX, e.clientY) ?? hoveredIdxRef.current;
          const elapsed = downPosRef.current ? Date.now() - downPosRef.current.time : 999;
          const moved = didMoveRef.current;

          setHolding(false);
          downPosRef.current = null;

          if (finalIdx !== null) {
            const chosen = GTA_WHEEL_OPTIONS[finalIdx];
            closeWheel();
            onSelectQuality(video, chosen.id);
            return;
          }

          // Quick tap without dragging -> keep GTA wheel open for 1-tap wedge click
          if (!moved && elapsed < 260) {
            return;
          }

          // Released in center hub / outside -> cancel cleanly
          closeWheel();
        }}
        onPointerCancel={() => {
          closeWheel();
        }}
        className={
          variant === 'button'
            ? `flex items-center gap-1.5 rounded-xl border px-3.5 py-2 text-xs font-medium select-none touch-none transition-all cursor-pointer ${
                open
                  ? 'border-white/30 bg-white/15 text-white scale-[0.98]'
                  : 'border-white/10 bg-white/5 text-slate-200 hover:bg-white/10'
              } ${className}`
            : `rounded-lg p-1.5 select-none touch-none transition-all cursor-pointer ${
                open
                  ? 'bg-white/20 text-white scale-105'
                  : 'text-slate-400 hover:bg-white/10 hover:text-white'
              } ${className}`
        }
      >
        <Download className="h-3.5 w-3.5 shrink-0" />
        {variant === 'button' && <span>{label}</span>}
      </button>

      {typeof document !== 'undefined' &&
        createPortal(
          <AnimatePresence>
            {open && anchor && (
              <motion.div
                ref={wheelRef}
                role="menu"
                aria-label="GTA radial download quality wheel"
                initial={{ opacity: 0, scale: 0.38, rotate: -22 }}
                animate={{ opacity: 1, scale: 1, rotate: 0 }}
                exit={{ opacity: 0, scale: 0.52, rotate: 12 }}
                transition={{ type: 'spring', stiffness: 460, damping: 26, mass: 0.8 }}
                style={{
                  position: 'fixed',
                  left: anchor.centerX - HALF,
                  top: anchor.centerY - HALF,
                  width: WHEEL_SIZE,
                  height: WHEEL_SIZE,
                  zIndex: 95,
                }}
                className="select-none"
                onPointerDown={(e) => e.stopPropagation()}
              >
                {/* Brief expanding GTA radial pulse ring on open */}
                <motion.div
                  aria-hidden="true"
                  initial={{ opacity: 0.75, scale: 0.45 }}
                  animate={{ opacity: 0, scale: 1.16 }}
                  transition={{ duration: 0.36, ease: 'easeOut' }}
                  className="pointer-events-none absolute inset-1 rounded-full border-2"
                  style={{ borderColor: 'var(--at-accent)' }}
                />

                {/* Frosted circular glass backing ring */}
                <div
                  aria-hidden="true"
                  className="pointer-events-none absolute inset-1.5 rounded-full shadow-[0_24px_60px_rgba(0,0,0,0.75)]"
                  style={{
                    backgroundColor: 'rgba(8, 12, 20, 0.56)',
                    backdropFilter: 'blur(22px) saturate(180%)',
                    WebkitBackdropFilter: 'blur(22px) saturate(180%)',
                  }}
                />

                {/* 6 GTA Segmented Radial Wedges */}
                <svg
                  viewBox={`0 0 ${WHEEL_SIZE} ${WHEEL_SIZE}`}
                  width={WHEEL_SIZE}
                  height={WHEEL_SIZE}
                  className="relative z-10 overflow-visible"
                >
                  {GTA_WHEEL_OPTIONS.map((opt, idx) => {
                    const isActive = hoveredIdx === idx;
                    const labelCenter = polarToXY(HALF, HALF, LABEL_R, -90 + idx * 60);

                    return (
                      <g
                        key={opt.id}
                        role="menuitem"
                        className="cursor-pointer"
                        onMouseEnter={() => {
                          if (!holding) {
                            setHoveredIdx(idx);
                            hoveredIdxRef.current = idx;
                          }
                        }}
                        onMouseLeave={() => {
                          if (!holding) {
                            setHoveredIdx(null);
                            hoveredIdxRef.current = null;
                          }
                        }}
                        onClick={(e) => {
                          e.stopPropagation();
                          closeWheel();
                          onSelectQuality(video, opt.id);
                        }}
                      >
                        <path
                          d={describeWedgePath(idx, isActive)}
                          fill={isActive ? 'var(--at-accent)' : 'rgba(15, 22, 34, 0.86)'}
                          fillOpacity={isActive ? 0.92 : 0.88}
                          stroke={isActive ? 'rgba(255,255,255,0.72)' : 'rgba(255,255,255,0.16)'}
                          strokeWidth={isActive ? 1.8 : 1}
                          className="transition-all duration-100"
                        />

                        {isActive && (
                          <path
                            d={describeOuterArcPath(idx)}
                            fill="none"
                            stroke="#ffffff"
                            strokeWidth={2.6}
                            strokeLinecap="round"
                            opacity={0.95}
                          />
                        )}

                        <g
                          transform={`translate(${labelCenter.x.toFixed(1)}, ${labelCenter.y.toFixed(1)})`}
                          className="pointer-events-none"
                        >
                          {opt.isAudio ? (
                            <>
                              <text
                                y={-2}
                                textAnchor="middle"
                                fill={isActive ? '#ffffff' : '#e2e8f0'}
                                fontSize={12}
                                fontWeight={700}
                              >
                                Audio
                              </text>
                              <text
                                y={11}
                                textAnchor="middle"
                                fill={isActive ? 'rgba(255,255,255,0.88)' : '#94a3b8'}
                                fontSize={9}
                                fontWeight={600}
                              >
                                OPUS
                              </text>
                            </>
                          ) : (
                            <>
                              <text
                                y={-2}
                                textAnchor="middle"
                                fill={isActive ? '#ffffff' : '#e2e8f0'}
                                fontSize={13}
                                fontWeight={800}
                              >
                                {opt.shortLabel}
                              </text>
                              <text
                                y={11}
                                textAnchor="middle"
                                fill={isActive ? 'rgba(255,255,255,0.88)' : '#94a3b8'}
                                fontSize={9}
                                fontWeight={600}
                              >
                                {opt.subLabel}
                              </text>
                            </>
                          )}
                        </g>
                      </g>
                    );
                  })}

                  {/* Rotating GTA Directional Indicator Needle on inner hub rim */}
                  {activePointerAngle !== null && (
                    <g
                      transform={`rotate(${activePointerAngle} ${HALF} ${HALF})`}
                      className="pointer-events-none"
                    >
                      <polygon
                        points={`${HALF},${HALF - INNER_R - 2} ${HALF - 5},${HALF - INNER_R + 7} ${HALF + 5},${HALF - INNER_R + 7}`}
                        fill="#ffffff"
                      />
                    </g>
                  )}
                </svg>

                {/* Center GTA Hub (live quality readout & cancel dead-zone) */}
                <button
                  type="button"
                  onClick={(e) => {
                    e.stopPropagation();
                    closeWheel();
                  }}
                  title="Cancel"
                  className="absolute left-1/2 top-1/2 z-20 flex h-[86px] w-[86px] -translate-x-1/2 -translate-y-1/2 flex-col items-center justify-center rounded-full border border-white/25 text-center shadow-[0_8px_24px_rgba(0,0,0,0.65),inset_0_1px_0_rgba(255,255,255,0.2)] cursor-pointer transition-colors"
                  style={{
                    backgroundColor: 'rgba(10, 14, 23, 0.94)',
                  }}
                >
                  {activeOption ? (
                    <>
                      <span className="text-sm font-extrabold leading-tight text-white">
                        {activeOption.shortLabel}
                      </span>
                      <span
                        className="mt-0.5 font-mono text-[10px] font-semibold tabular-nums"
                        style={{ color: 'var(--at-accent-text)' }}
                      >
                        {formatEstMb(activeOption.mbPerMin)}
                      </span>
                      <span className="mt-0.5 text-[9px] font-medium uppercase tracking-wider text-slate-400">
                        {holding ? 'Release' : 'Save'}
                      </span>
                    </>
                  ) : (
                    <>
                      {holding ? (
                        <Download
                          className="h-4 w-4 mb-0.5"
                          style={{ color: 'var(--at-accent-text)' }}
                        />
                      ) : (
                        <Music2 className="h-4 w-4 mb-0.5 text-slate-400 hidden" />
                      )}
                      <span className="text-[11px] font-bold tracking-wide text-white">
                        {holding ? 'SLIDE' : 'PICK'}
                      </span>
                      <span className="text-[9px] text-slate-400">
                        {holding ? 'Cancel' : 'Close'}
                      </span>
                    </>
                  )}
                </button>
              </motion.div>
            )}
          </AnimatePresence>,
          document.body
        )}
    </>
  );
}
