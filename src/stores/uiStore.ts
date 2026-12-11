import { create } from 'zustand';
import { invoke } from '@tauri-apps/api/core';
import {
  DEFAULT_FINGERPRINT_RANDOMIZE_PREFS,
  loadFingerprintRandomizePrefs,
  saveFingerprintRandomizePrefs,
  type FingerprintRandomizePrefs,
} from '../lib/fingerprintPrefs';
import {
  DEFAULT_PROFILE_SETTINGS,
  loadDefaultProfileSettings,
  saveDefaultProfileSettings,
  type DefaultProfileSettings,
} from '../lib/profileDefaults';

export type Language = 'pl' | 'en';
export type ThemeColor = 'default' | 'emerald' | 'blue' | 'purple' | 'amber' | 'rose' | 'cyan';
export type AppStyle =
  | 'obsidian'
  | 'swiss-light'
  | 'arctic-frost'
  | 'nordic-slate'
  | 'tokyo-night'
  | 'terminal-green'
  | 'sandstone'
  | 'crimson-carbon';
export type RadiusStyle = 'sharp' | 'balanced' | 'soft';

export interface AppStyleOption {
  id: AppStyle;
  label: string;
  labelEn: string;
  mode: 'dark' | 'light';
  desc: string;
  descEn: string;
  preview: {
    bg: string;
    sidebar: string;
    card: string;
    border: string;
    primary: string;
    text: string;
  };
}

export const APP_STYLE_OPTIONS: AppStyleOption[] = [
  {
    id: 'obsidian',
    label: 'Obsidian Noir',
    labelEn: 'Obsidian Noir',
    mode: 'dark',
    desc: 'Czysty czarny monochrome OLED z wysokim kontrastem',
    descEn: 'Pure OLED monochrome canvas with crisp 1px borders',
    preview: {
      bg: '#0a0a0a',
      sidebar: '#080808',
      card: '#111111',
      border: '#222222',
      primary: '#ffffff',
      text: '#fafafa',
    },
  },
  {
    id: 'swiss-light',
    label: 'Swiss Paper',
    labelEn: 'Swiss Paper',
    mode: 'light',
    desc: 'Jasny minimalistyczny styl edytorski z wyraźną typografią',
    descEn: 'Warm paper light surface with sharp architectural hairlines',
    preview: {
      bg: '#f5f5f2',
      sidebar: '#ecece8',
      card: '#ffffff',
      border: '#deded9',
      primary: '#111113',
      text: '#111113',
    },
  },
  {
    id: 'arctic-frost',
    label: 'Arctic Frost',
    labelEn: 'Arctic Frost',
    mode: 'light',
    desc: 'Chłodny dzienny motyw o lekko stalowych powierzchniach',
    descEn: 'Cool slate daylight palette engineered for bright rooms',
    preview: {
      bg: '#edf2f7',
      sidebar: '#e2e8f0',
      card: '#f8fafc',
      border: '#cbd5e1',
      primary: '#0f172a',
      text: '#0f172a',
    },
  },
  {
    id: 'nordic-slate',
    label: 'Nordic Slate',
    labelEn: 'Nordic Slate',
    mode: 'dark',
    desc: 'Stalowy ciemny grafit z błękitnymi akcentami arktycznymi',
    descEn: 'Deep Nordic graphite paired with cool arctic steel highlights',
    preview: {
      bg: '#0d1117',
      sidebar: '#0a0e14',
      card: '#131922',
      border: '#242f3d',
      primary: '#58a6ff',
      text: '#e6edf3',
    },
  },
  {
    id: 'tokyo-night',
    label: 'Midnight Indigo',
    labelEn: 'Midnight Indigo',
    mode: 'dark',
    desc: 'Głęboki nocny granat z kobaltowymi detalami interfejsu',
    descEn: 'Low-glare midnight indigo with cobalt telemetry accents',
    preview: {
      bg: '#0c0e16',
      sidebar: '#090b12',
      card: '#121523',
      border: '#222840',
      primary: '#7aa2f7',
      text: '#c0caf5',
    },
  },
  {
    id: 'terminal-green',
    label: 'Phosphor CRT',
    labelEn: 'Phosphor CRT',
    mode: 'dark',
    desc: 'Surowy terminalowy styl fosforowy w odcieniach zieleni',
    descEn: 'High-contrast tactical green phosphor console aesthetic',
    preview: {
      bg: '#050a06',
      sidebar: '#030704',
      card: '#08110a',
      border: '#17301e',
      primary: '#22c55e',
      text: '#dcfce7',
    },
  },
  {
    id: 'sandstone',
    label: 'Espresso Brass',
    labelEn: 'Espresso Brass',
    mode: 'dark',
    desc: 'Ciepłe ciemne espresso połączone z mosiężnym złotem',
    descEn: 'Warm roasted espresso surfaces with muted brass accents',
    preview: {
      bg: '#13110f',
      sidebar: '#0e0d0b',
      card: '#1a1714',
      border: '#2c2620',
      primary: '#e5a93c',
      text: '#f2ebe1',
    },
  },
  {
    id: 'crimson-carbon',
    label: 'Carbon Red',
    labelEn: 'Carbon Red',
    mode: 'dark',
    desc: 'Węglowa czerń przełamana sygnałową czerwienią',
    descEn: 'Matte carbon dark chassis with precision signal red',
    preview: {
      bg: '#090809',
      sidebar: '#060506',
      card: '#100d0f',
      border: '#261b1f',
      primary: '#ef4444',
      text: '#f5f1f2',
    },
  },
];

export interface ThemeOption {
  id: ThemeColor;
  nameKey: 'themeDefault' | 'themeEmerald' | 'themeBlue' | 'themePurple' | 'themeCyan' | 'themeAmber' | 'themeRose';
  color: string;
}

export const THEME_OPTIONS: ThemeOption[] = [
  { id: 'default', nameKey: 'themeDefault', color: '#a1a1aa' },
  { id: 'emerald', nameKey: 'themeEmerald', color: '#10b981' },
  { id: 'blue', nameKey: 'themeBlue', color: '#3b82f6' },
  { id: 'purple', nameKey: 'themePurple', color: '#a855f7' },
  { id: 'cyan', nameKey: 'themeCyan', color: '#06b6d4' },
  { id: 'amber', nameKey: 'themeAmber', color: '#f59e0b' },
  { id: 'rose', nameKey: 'themeRose', color: '#f43f5e' },
];

interface UIState {
  zoomLevel: number;
  zoomIn: () => void;
  zoomOut: () => void;
  setZoom: (level: number) => void;
  resetZoom: () => void;
  language: Language;
  setLanguage: (lang: Language) => void;
  appStyle: AppStyle;
  setAppStyle: (style: AppStyle) => void;
  radiusStyle: RadiusStyle;
  setRadiusStyle: (radius: RadiusStyle) => void;
  themeColor: ThemeColor;
  setThemeColor: (color: ThemeColor) => void;
  fingerprintRandomizePrefs: FingerprintRandomizePrefs;
  setFingerprintRandomizePref: (key: keyof FingerprintRandomizePrefs, value: boolean) => void;
  setAllFingerprintRandomizePrefs: (enabled: boolean) => void;
  resetFingerprintRandomizePrefs: () => void;
  defaultProfileSettings: DefaultProfileSettings;
  updateDefaultProfileSetting: <K extends keyof DefaultProfileSettings>(
    key: K,
    value: DefaultProfileSettings[K]
  ) => void;
  resetDefaultProfileSettings: () => void;
  expectedCountry: string;
  ipChangeGuardEnabled: boolean;
  setExpectedCountry: (code: string) => void;
  setIpChangeGuardEnabled: (enabled: boolean) => void;
  syncGuardianToBackend: () => void;
}

const STORAGE_KEY = 'aether_ui_scale_v4';
const LANG_STORAGE_KEY = 'aether_language';
const THEME_STORAGE_KEY = 'aether_theme_color';
const APP_STYLE_STORAGE_KEY = 'aether_app_style';
const RADIUS_STORAGE_KEY = 'aether_ui_radius';
export const PRESET_ZOOM_LEVELS = [90, 100, 110, 125, 140, 150];

export function applyAppStyle(style: AppStyle): void {
  const doc = document.documentElement;
  const option = APP_STYLE_OPTIONS.find((s) => s.id === style) ?? APP_STYLE_OPTIONS[0];
  doc.setAttribute('data-style', option.id);
  doc.setAttribute('data-style-mode', option.mode);
  try {
    localStorage.setItem(APP_STYLE_STORAGE_KEY, option.id);
  } catch {
    // Ignore storage errors
  }
}

function getInitialAppStyle(): AppStyle {
  try {
    const saved = localStorage.getItem(APP_STYLE_STORAGE_KEY) as AppStyle;
    if (APP_STYLE_OPTIONS.some((s) => s.id === saved)) {
      applyAppStyle(saved);
      return saved;
    }
  } catch {}
  applyAppStyle('obsidian');
  return 'obsidian';
}

export function applyRadiusStyle(radius: RadiusStyle): void {
  const doc = document.documentElement;
  doc.setAttribute('data-radius', radius);
  try {
    localStorage.setItem(RADIUS_STORAGE_KEY, radius);
  } catch {
    // Ignore storage errors
  }
}

function getInitialRadiusStyle(): RadiusStyle {
  try {
    const saved = localStorage.getItem(RADIUS_STORAGE_KEY) as RadiusStyle;
    if (saved === 'sharp' || saved === 'balanced' || saved === 'soft') {
      applyRadiusStyle(saved);
      return saved;
    }
  } catch {}
  applyRadiusStyle('balanced');
  return 'balanced';
}

export function applyThemeColor(theme: ThemeColor): void {
  const doc = document.documentElement;
  doc.setAttribute('data-theme', theme);
  try {
    localStorage.setItem(THEME_STORAGE_KEY, theme);
  } catch {
    // Ignore storage errors
  }
}

function getInitialTheme(): ThemeColor {
  try {
    const saved = localStorage.getItem(THEME_STORAGE_KEY) as ThemeColor;
    if (['default', 'emerald', 'blue', 'purple', 'amber', 'rose', 'cyan'].includes(saved)) {
      applyThemeColor(saved);
      return saved;
    }
  } catch (e) {}
  applyThemeColor('default');
  return 'default';
}

function getInitialLanguage(): Language {
  try {
    const saved = localStorage.getItem(LANG_STORAGE_KEY);
    if (saved === 'en' || saved === 'pl') return saved;
  } catch (e) {}
  return 'en';
}

export function applyScale(level: number): number {
  const clamped = Math.max(85, Math.min(160, level));
  const doc = document.documentElement;

  // AGGRESSIVELY PURGE any broken CSS zoom property
  try {
    doc.style.removeProperty('zoom');
    document.body.style.removeProperty('zoom');
    (doc.style as any).zoom = '1';
    (document.body.style as any).zoom = '1';
  } catch (e) {
    // Ignore
  }

  // Calculate clean root rem font size (15.5px = 100%)
  // Tailwind v4 uses rem for text, padding, margins, heights, widths
  // Changing root font-size scales the entire UI proportionally without breaking viewport boundaries!
  const baseFontSize = (15.5 * clamped) / 100;
  doc.style.fontSize = `${baseFontSize}px`;
  doc.style.setProperty('--ui-scale', (clamped / 100).toString());

  try {
    localStorage.setItem(STORAGE_KEY, clamped.toString());
  } catch (e) {
    // Ignore storage errors
  }
  return clamped;
}

function getInitialScale(): number {
  // Purge any broken legacy zoom/scale keys from older builds
  try {
    localStorage.removeItem('aether_ui_zoom');
    localStorage.removeItem('aether_ui_scale');
    localStorage.removeItem('aether_ui_scale_v2');
    localStorage.removeItem('aether_ui_scale_v3');
  } catch (e) {}

  try {
    const saved = localStorage.getItem(STORAGE_KEY);
    if (saved) {
      const parsed = parseInt(saved, 10);
      if (!isNaN(parsed) && parsed >= 85 && parsed <= 160) {
        applyScale(parsed);
        return parsed;
      }
    }
  } catch (e) {
    // Fallback to 100%
  }

  applyScale(100);
  return 100;
}

export const useUIStore = create<UIState>((set) => ({
  zoomLevel: getInitialScale(),

  zoomIn: () =>
    set((state) => {
      // Find the next preset level higher than current, or +10
      const nextPreset = PRESET_ZOOM_LEVELS.find((lvl) => lvl > state.zoomLevel);
      const target = nextPreset ?? state.zoomLevel + 10;
      const next = applyScale(target);
      return { zoomLevel: next };
    }),

  zoomOut: () =>
    set((state) => {
      // Find the closest preset level lower than current, or -10
      const prevPreset = [...PRESET_ZOOM_LEVELS].reverse().find((lvl) => lvl < state.zoomLevel);
      const target = prevPreset ?? state.zoomLevel - 10;
      const next = applyScale(target);
      return { zoomLevel: next };
    }),

  setZoom: (level: number) =>
    set(() => {
      const next = applyScale(level);
      return { zoomLevel: next };
    }),

  resetZoom: () =>
    set(() => {
      const next = applyScale(100);
      return { zoomLevel: next };
    }),

  language: getInitialLanguage(),

  setLanguage: (lang: Language) => {
    try {
      localStorage.setItem(LANG_STORAGE_KEY, lang);
    } catch (e) {}
    set({ language: lang });
  },

  appStyle: getInitialAppStyle(),

  setAppStyle: (style: AppStyle) => {
    applyAppStyle(style);
    set({ appStyle: style });
  },

  radiusStyle: getInitialRadiusStyle(),

  setRadiusStyle: (radius: RadiusStyle) => {
    applyRadiusStyle(radius);
    set({ radiusStyle: radius });
  },

  themeColor: getInitialTheme(),

  setThemeColor: (color: ThemeColor) => {
    applyThemeColor(color);
    set({ themeColor: color });
  },

  fingerprintRandomizePrefs: loadFingerprintRandomizePrefs(),

  setFingerprintRandomizePref: (key, value) =>
    set((state) => {
      const next = { ...state.fingerprintRandomizePrefs, [key]: value };
      saveFingerprintRandomizePrefs(next);
      return { fingerprintRandomizePrefs: next };
    }),

  setAllFingerprintRandomizePrefs: (enabled) =>
    set(() => {
      const next: FingerprintRandomizePrefs = {
        osType: enabled,
        browserType: enabled,
        userAgent: enabled,
        screenResolution: enabled,
        timezone: enabled,
        hardware: enabled,
        webrtcPolicy: enabled,
        noiseProtection: enabled,
      };
      saveFingerprintRandomizePrefs(next);
      return { fingerprintRandomizePrefs: next };
    }),

  resetFingerprintRandomizePrefs: () =>
    set(() => {
      const next = { ...DEFAULT_FINGERPRINT_RANDOMIZE_PREFS };
      saveFingerprintRandomizePrefs(next);
      return { fingerprintRandomizePrefs: next };
    }),

  defaultProfileSettings: loadDefaultProfileSettings(),

  updateDefaultProfileSetting: (key, value) =>
    set((state) => {
      const next = { ...state.defaultProfileSettings, [key]: value };
      saveDefaultProfileSettings(next);
      return { defaultProfileSettings: next };
    }),

  resetDefaultProfileSettings: () =>
    set(() => {
      const next = { ...DEFAULT_PROFILE_SETTINGS };
      saveDefaultProfileSettings(next);
      return { defaultProfileSettings: next };
    }),

  expectedCountry: (() => {
    try {
      return localStorage.getItem('aether_expected_country') || 'PL';
    } catch {
      return 'PL';
    }
  })(),

  ipChangeGuardEnabled: (() => {
    try {
      return localStorage.getItem('aether_ip_change_guard') !== 'false';
    } catch {
      return true;
    }
  })(),

  setExpectedCountry: (code: string) =>
    set((state) => {
      const clean = (code || 'PL').trim().toUpperCase();
      try {
        localStorage.setItem('aether_expected_country', clean);
      } catch {}
      if (typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window) {
        invoke('update_guardian_settings', {
          settings: {
            expectedCountry: clean,
            ipChangeGuardEnabled: state.ipChangeGuardEnabled,
            checkIntervalSec: 12,
          },
        }).catch(() => {});
      }
      return { expectedCountry: clean };
    }),

  setIpChangeGuardEnabled: (enabled: boolean) =>
    set((state) => {
      try {
        localStorage.setItem('aether_ip_change_guard', String(enabled));
      } catch {}
      if (typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window) {
        invoke('update_guardian_settings', {
          settings: {
            expectedCountry: state.expectedCountry,
            ipChangeGuardEnabled: enabled,
            checkIntervalSec: 12,
          },
        }).catch(() => {});
      }
      return { ipChangeGuardEnabled: enabled };
    }),

  syncGuardianToBackend: () => {
    const { expectedCountry, ipChangeGuardEnabled } = useUIStore.getState();
    if (typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window) {
      invoke('update_guardian_settings', {
        settings: {
          expectedCountry,
          ipChangeGuardEnabled,
          checkIntervalSec: 12,
        },
      }).catch(() => {});
    }
  },
}));
