import type {
  Appearance,
  AppearanceColors,
  AppearanceTheme,
} from '../api-types';

/**
 * Пресеты темы. Цвета «Тёмная» и «Светлая» совпадают с токенами app.css,
 * поэтому выбор этих пресетов сохраняет привычный вид. «Полночь» и «Тёплая» —
 * самостоятельные наборы, которые контракт помечает как `theme: "custom"`.
 */
export type ThemePresetId = 'dark' | 'light' | 'midnight' | 'warm';

export interface ThemePreset {
  id: ThemePresetId;
  name: string;
  /** Базовая схема для `data-theme` и `color-scheme`. */
  theme: AppearanceTheme;
  colors: AppearanceColors;
}

/** Шрифт по умолчанию — тот же, что в app.css. */
export const DEFAULT_FONT_STACK = '"Inter", "Segoe UI Variable Text", system-ui, -apple-system, "Segoe UI", Roboto, "Helvetica Neue", Arial, sans-serif';

/** Если `queryLocalFonts` недоступен (или пользователь не дал доступ). */
export const FALLBACK_FONTS = [
  'system-ui',
  'Segoe UI',
  'Arial',
  'Georgia',
  'Verdana',
  'Tahoma',
  'Courier New',
];

const darkColors: AppearanceColors = {
  bg: '#0b0c0f',
  surface: '#121418',
  surface2: '#181b21',
  text: '#e8eaed',
  muted: '#8a919e',
  accent: '#5b8cff',
  accentText: '#ffffff',
  bubbleOwn: '#24406e',
  bubblePeer: '#1b212c',
};

const lightColors: AppearanceColors = {
  bg: '#f6f7f9',
  surface: '#ffffff',
  surface2: '#eef1f6',
  text: '#14181f',
  muted: '#5c6673',
  accent: '#2f6fed',
  accentText: '#ffffff',
  bubbleOwn: '#dbe7ff',
  bubblePeer: '#eef1f6',
};

export const THEME_PRESETS: ThemePreset[] = [
  { id: 'dark', name: 'Тёмная', theme: 'dark', colors: darkColors },
  { id: 'light', name: 'Светлая', theme: 'light', colors: lightColors },
  {
    id: 'midnight',
    name: 'Полночь',
    theme: 'custom',
    colors: {
      bg: '#060913',
      surface: '#0c1220',
      surface2: '#111a2c',
      text: '#e4e9f5',
      muted: '#8a94ad',
      accent: '#6aa5ff',
      accentText: '#04101f',
      bubbleOwn: '#1c3358',
      bubblePeer: '#101827',
    } as AppearanceColors,
  },
  {
    id: 'warm',
    name: 'Тёплая',
    theme: 'custom',
    colors: {
      bg: '#f7f1e7',
      surface: '#fffaf2',
      surface2: '#f2e9dc',
      text: '#2b241c',
      muted: '#6d6153',
      accent: '#b8642f',
      accentText: '#ffffff',
      bubbleOwn: '#f0d7bf',
      bubblePeer: '#f3ebdf',
    } as AppearanceColors,
  },
];

export function presetById(id: string): ThemePreset | undefined {
  return THEME_PRESETS.find((preset) => preset.id === id);
}

export function pickColors(id: ThemePresetId): AppearanceColors {
  const preset = presetById(id) ?? THEME_PRESETS[0];
  return { ...preset.colors };
}

export const DEFAULT_APPEARANCE: Appearance = {
  version: 1,
  theme: 'dark',
  colors: { ...darkColors },
  background: {
    kind: 'none',
    presetId: null,
    blur: 0,
    dim: 30,
    opacity: 100,
    fit: 'cover',
  },
  font: { family: null, size: 14 },
  radius: 10,
  density: 'cozy',
};

export function cloneAppearance(value: Appearance): Appearance {
  return {
    version: 1,
    theme: value.theme,
    colors: { ...value.colors },
    background: { ...value.background },
    font: { ...value.font },
    radius: value.radius,
    density: value.density,
  };
}

/**
 * Снимок для сервера: `presetId: null` не отправляем — контракт описывает
 * поле только строкой, а сервер отвергает null. При чтении отсутствие поля
 * нормализуется в null.
 */
export function toWireAppearance(value: Appearance): Appearance {
  const wire = cloneAppearance(value);
  if (wire.background.presetId === null) {
    delete (wire.background as { presetId?: string | null }).presetId;
  }
  return wire;
}

export function isHexColor(value: string): boolean {
  return /^#[0-9a-f]{6}$/i.test(value);
}

/** Нормализует `#rgb`/`#rrggbb` и произвольный мусор в валидный `#rrggbb`. */
export function normalizeHex(value: string, fallback: string): string {
  const trimmed = value.trim();
  if (/^#[0-9a-f]{6}$/i.test(trimmed)) return trimmed.toLowerCase();
  if (/^#[0-9a-f]{3}$/i.test(trimmed)) {
    const [, r, g, b] = trimmed.toLowerCase();
    return `#${r}${r}${g}${g}${b}${b}`;
  }
  return fallback;
}

function channel(value: number): number {
  const c = value / 255;
  return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
}

export function relativeLuminance(hex: string): number {
  const color = normalizeHex(hex, '#000000').slice(1);
  const r = parseInt(color.slice(0, 2), 16);
  const g = parseInt(color.slice(2, 4), 16);
  const b = parseInt(color.slice(4, 6), 16);
  return 0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b);
}

export function contrastRatio(a: string, b: string): number {
  const la = relativeLuminance(a);
  const lb = relativeLuminance(b);
  const lighter = Math.max(la, lb);
  const darker = Math.min(la, lb);
  return (lighter + 0.05) / (darker + 0.05);
}

/** Белый или чёрный — что читается лучше на указанном фоне. */
export function contrastText(background: string): '#ffffff' | '#000000' {
  return contrastRatio(background, '#ffffff') >= contrastRatio(background, '#000000')
    ? '#ffffff'
    : '#000000';
}

export function isDarkColor(hex: string): boolean {
  return relativeLuminance(hex) < 0.35;
}

/** Приводит произвольный JSON к известной форме, сохраняя известные поля. */
export function normalizeAppearance(raw: unknown): Appearance {
  const fallback = cloneAppearance(DEFAULT_APPEARANCE);
  if (!raw || typeof raw !== 'object') return fallback;

  const value = raw as Record<string, unknown>;
  const colors = (value.colors ?? {}) as Record<string, unknown>;
  const background = (value.background ?? {}) as Record<string, unknown>;
  const font = (value.font ?? {}) as Record<string, unknown>;

  const readColor = (key: keyof AppearanceColors, base: string): string => {
    const candidate = colors[key];
    return typeof candidate === 'string' ? normalizeHex(candidate, base) : base;
  };

  const nextColors: AppearanceColors = {
    bg: readColor('bg', fallback.colors.bg),
    surface: readColor('surface', fallback.colors.surface),
    surface2: readColor('surface2', fallback.colors.surface2),
    text: readColor('text', fallback.colors.text),
    muted: readColor('muted', fallback.colors.muted),
    accent: readColor('accent', fallback.colors.accent),
    accentText: readColor('accentText', fallback.colors.accentText),
    bubbleOwn: readColor('bubbleOwn', fallback.colors.bubbleOwn),
    bubblePeer: readColor('bubblePeer', fallback.colors.bubblePeer),
  };

  const theme: AppearanceTheme =
    value.theme === 'dark' || value.theme === 'light' || value.theme === 'custom'
      ? value.theme
      : fallback.theme;

  const kind =
    background.kind === 'preset' || background.kind === 'custom' || background.kind === 'none'
      ? background.kind
      : fallback.background.kind;
  const fit =
    background.fit === 'cover' || background.fit === 'contain' || background.fit === 'tile'
      ? background.fit
      : fallback.background.fit;

  const number = (input: unknown, min: number, max: number, base: number): number =>
    typeof input === 'number' && Number.isFinite(input)
      ? Math.min(max, Math.max(min, Math.round(input)))
      : base;

  const family =
    typeof font.family === 'string' && font.family.trim()
      ? font.family.trim().slice(0, 64)
      : null;

  return {
    version: 1,
    theme,
    colors: nextColors,
    background: {
      kind,
      presetId:
        kind === 'preset' && typeof background.presetId === 'string'
          ? background.presetId
          : null,
      blur: number(background.blur, 0, 40, fallback.background.blur),
      dim: number(background.dim, 0, 100, fallback.background.dim),
      opacity: number(background.opacity, 0, 100, fallback.background.opacity),
      fit,
    },
    font: {
      family,
      size: number(font.size, 12, 20, fallback.font.size),
    },
    radius: number(value.radius, 0, 24, fallback.radius),
    density: value.density === 'compact' ? 'compact' : 'cozy',
  };
}
