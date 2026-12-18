import type { ThemeConfig, ThemePreset, ThemePresetId } from '../types';

export const THEME_PRESETS: ThemePreset[] = [
  {
    id: 'obsidian-crimson',
    name: 'Obsidian Crimson',
    subtitle: 'Deep cinema obsidian with razor-sharp red transport accents',
    windowsEffect: 'Acrylic Dark',
    bg: '#0B0D13',
    surfaceSolid: '#151924',
    surfaceElevated: '#1F2536',
    accent: '#E50914',
    accentSoft: 'rgba(229, 9, 20, 0.20)',
    accentText: '#FF4D57',
    border: 'rgba(148, 197, 255, 0.12)',
    slintBgHex: '#0b0d13',
    slintSurfaceHex: '#151924',
    slintAccentHex: '#e50914',
  },
  {
    id: 'mica-cyan',
    name: 'Windows 11 Mica Cyan',
    subtitle: 'Cool Fluent slate calibrated for native Windows 11 DWM Mica',
    windowsEffect: 'Windows 11 Mica',
    bg: '#0A101B',
    surfaceSolid: '#131C2B',
    surfaceElevated: '#1A2840',
    accent: '#06B6D4',
    accentSoft: 'rgba(6, 182, 212, 0.20)',
    accentText: '#22D3EE',
    border: 'rgba(148, 197, 255, 0.12)',
    slintBgHex: '#0a101b',
    slintSurfaceHex: '#131c2b',
    slintAccentHex: '#06b6d4',
  },
  {
    id: 'oled-violet',
    name: 'Pure OLED Ultraviolet',
    subtitle: 'True zero-luminance black canvas engineered for HDR OLED monitors',
    windowsEffect: 'OLED Mica Alt',
    bg: '#000000',
    surfaceSolid: '#10111A',
    surfaceElevated: '#181A28',
    accent: '#8B5CF6',
    accentSoft: 'rgba(139, 92, 246, 0.22)',
    accentText: '#A78BFA',
    border: 'rgba(148, 197, 255, 0.12)',
    slintBgHex: '#000000',
    slintSurfaceHex: '#10111a',
    slintAccentHex: '#8b5cf6',
  },
  {
    id: 'charcoal-amber',
    name: 'Warm Charcoal Amber',
    subtitle: 'Mastering-studio tungsten amber paired with smoked charcoal glass',
    windowsEffect: 'Warm Acrylic',
    bg: '#0F0D0C',
    surfaceSolid: '#1A1715',
    surfaceElevated: '#26221E',
    accent: '#F59E0B',
    accentSoft: 'rgba(245, 158, 11, 0.20)',
    accentText: '#FBBF24',
    border: 'rgba(148, 197, 255, 0.12)',
    slintBgHex: '#0f0d0c',
    slintSurfaceHex: '#1a1715',
    slintAccentHex: '#f59e0b',
  },
];

export const DEFAULT_THEME_CONFIG: ThemeConfig = {
  presetId: 'mica-cyan',
  glassOpacity: 0.72,
  blurRadius: 20,
  vibrancyMode: 'mica',
};

export function getPresetById(id: ThemePresetId): ThemePreset {
  return THEME_PRESETS.find((t) => t.id === id) ?? THEME_PRESETS[0];
}

function hexToRgbTuple(hex: string): string {
  const clean = hex.replace('#', '');
  const r = parseInt(clean.slice(0, 2), 16);
  const g = parseInt(clean.slice(2, 4), 16);
  const b = parseInt(clean.slice(4, 6), 16);
  return `${r}, ${g}, ${b}`;
}

export function applyThemeToDocument(config: ThemeConfig): void {
  const preset = getPresetById(config.presetId);
  const root = document.documentElement;
  const rgb = hexToRgbTuple(preset.surfaceSolid);
  const elevatedRgb = hexToRgbTuple(preset.surfaceElevated);

  root.style.setProperty('--at-bg', preset.bg);
  root.style.setProperty('--at-surface', `rgba(${rgb}, ${config.glassOpacity})`);
  root.style.setProperty('--at-surface-solid', preset.surfaceSolid);
  root.style.setProperty(
    '--at-surface-elevated',
    `rgba(${elevatedRgb}, ${Math.min(0.95, config.glassOpacity + 0.08)})`
  );
  root.style.setProperty('--at-border', preset.border);
  root.style.setProperty('--at-accent', preset.accent);
  root.style.setProperty('--at-accent-soft', preset.accentSoft);
  root.style.setProperty('--at-accent-text', preset.accentText);
  root.style.setProperty('--at-blur', `${config.blurRadius}px`);
  root.style.setProperty('--at-glass-opacity', `${config.glassOpacity}`);
}
