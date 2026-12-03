import type {
  Appearance,
  AppearanceColors,
  AppearanceEnvelope,
  BackgroundFit,
  BackgroundPreset,
} from './api-types';
import { transport } from './transport';
import {
  cloneAppearance,
  contrastText,
  DEFAULT_APPEARANCE,
  DEFAULT_FONT_STACK,
  isDarkColor,
  isHexColor,
  normalizeAppearance,
  pickColors,
  presetById,
  toWireAppearance,
  type ThemePresetId,
} from './appearance/presets';
import {
  blobToDataUrl,
  loadCustomBackground,
  removeCustomBackground,
  saveCustomBackground,
} from './appearance/storage';

const STORAGE_KEY = 'mm.appearance.v1';
const SAVE_DEBOUNCE_MS = 300;
const PUSH_DEBOUNCE_MS = 1000;

interface StoredAppearance {
  appearance: Appearance;
  updated_at: number;
}

/**
 * Оформление пользователя: токены темы, фон, шрифт, радиус и плотность.
 *
 * Локально — источник истины для мгновенного применения и офлайна
 * (localStorage + IndexedDB). На сервер уходит только снимок `appearance`;
 * байты своего фона не покидают устройство.
 */
class AppearanceStore {
  current = $state<Appearance>(cloneAppearance(DEFAULT_APPEARANCE));
  /** Время последнего изменения — по нему разрешается конфликт с сервером. */
  updatedAt = $state(0);
  presets = $state<BackgroundPreset[]>([]);
  /** Готовые URL пресетов: в браузере прямые, в Tauri — data URL из Rust. */
  presetUrls = $state<Record<string, string>>({});
  /** URL текущего фона: data: для своего и пресета, null — нет загруженного. */
  backgroundUrl = $state<string | null>(null);
  syncing = $state(false);

  private ready = false;
  private canSync = false;
  private saveTimer: number | undefined;
  private pushTimer: number | undefined;
  private changeRevision = 0;
  private pulling = false;
  private pushing = false;
  private dirty = false;

  get colors(): AppearanceColors {
    return this.current.colors;
  }

  get background() {
    return this.current.background;
  }

  get font() {
    return this.current.font;
  }

  /** Вызывается один раз при старте: читает localStorage и применяет токены. */
  init(): void {
    if (this.ready) return;
    this.ready = true;
    this.readLocal();
    this.current.colors.accentText = contrastText(this.current.colors.accent);
    this.apply();
    void this.refreshBackground();
  }

  /** Публичный вход для тех, кому достаточно локального состояния. */
  load(): void {
    this.init();
  }

  // ── применение ──────────────────────────────────────────────────────────

  /** Токены на `<html>`: data-theme, data-density, data-background + CSS-переменные. */
  apply(): void {
    if (typeof document === 'undefined') return;

    const root = document.documentElement;
    const colors = this.current.colors;
    const active = this.current.background.kind !== 'none' && this.backgroundUrl !== null;

    root.dataset.theme = isDarkColor(colors.bg) ? 'dark' : 'light';
    root.style.colorScheme = isDarkColor(colors.bg) ? 'dark' : 'light';
    root.dataset.density = this.current.density;
    root.dataset.background = active ? 'on' : 'off';

    // С активным фоном подложка становится полупрозрачной: слой фона виден,
    // но текст и панели сохраняют контраст.
    root.style.setProperty(
      '--bg',
      active ? `color-mix(in srgb, ${colors.bg} 52%, transparent)` : colors.bg,
    );
    root.style.setProperty('--surface', colors.surface);
    root.style.setProperty('--surface-2', colors.surface2);
    root.style.setProperty('--border', `color-mix(in srgb, ${colors.text} 14%, ${colors.surface})`);
    root.style.setProperty('--text', colors.text);
    root.style.setProperty('--muted', colors.muted);
    root.style.setProperty('--accent', colors.accent);
    root.style.setProperty('--accent-text', colors.accentText);
    root.style.setProperty('--radius', `${this.current.radius}px`);
    root.style.setProperty('--radius-card', `${this.current.radius + 2}px`);
    root.style.setProperty('--app-font-size', `${this.current.font.size}px`);

    const family = this.current.font.family;
    root.style.setProperty(
      '--font',
      family ? `"${family.replace(/"/g, '')}", ${DEFAULT_FONT_STACK}` : DEFAULT_FONT_STACK,
    );
  }

  // ── тема и цвета ────────────────────────────────────────────────────────

  applyThemePreset(id: ThemePresetId): void {
    const preset = presetById(id);
    if (!preset) return;
    const colors = { ...pickColors(id) };
    colors.accentText = contrastText(colors.accent);
    this.current = {
      ...this.current,
      theme: preset.theme,
      colors,
    };
    this.changed();
  }

  setColor(key: 'bg' | 'surface' | 'text' | 'accent', value: string): void {
    if (!isHexColor(value)) return;
    this.current.colors[key] = value.toLowerCase();
    if (key === 'accent') this.current.colors.accentText = contrastText(value);
    this.current.theme = 'custom';
    this.changed();
  }

  /** «Сбросить»: возвращает цвета ближайшего базового пресета. */
  resetColors(): void {
    this.applyThemePreset(isDarkColor(this.current.colors.bg) ? 'dark' : 'light');
  }

  // ── фон ─────────────────────────────────────────────────────────────────

  setBackgroundKind(kind: 'preset' | 'custom' | 'none'): void {
    const background = this.current.background;
    if (kind === 'none') {
      background.kind = 'none';
      background.presetId = null;
    } else if (kind === 'custom') {
      background.kind = 'custom';
    } else {
      background.kind = 'preset';
      background.presetId ??= this.presets[0]?.id ?? null;
    }
    this.changed();
    void this.refreshBackground();
  }

  selectBackgroundPreset(id: string): void {
    this.current.background.kind = 'preset';
    this.current.background.presetId = id;
    this.changed();
    void this.refreshBackground();
  }

  setBackgroundOption(
    key: 'blur' | 'dim' | 'opacity',
    value: number,
  ): void {
    const limits: Record<typeof key, [number, number]> = {
      blur: [0, 40],
      dim: [0, 100],
      opacity: [0, 100],
    };
    const [min, max] = limits[key];
    this.current.background[key] = Math.min(max, Math.max(min, Math.round(value)));
    this.changed();
  }

  setBackgroundFit(fit: BackgroundFit): void {
    this.current.background.fit = fit;
    this.changed();
  }

  /** Свой фон: проверка, запись в IndexedDB, замена прежнего. */
  async uploadCustomBackground(file: File): Promise<void> {
    if (!file.type.startsWith('image/')) throw new Error('Выберите файл изображения');
    if (file.size > 15 * 1024 * 1024) throw new Error('Файл больше 15 МБ');

    await saveCustomBackground(file);
    this.current.background.kind = 'custom';
    this.current.background.presetId = null;
    this.changed();
    await this.refreshBackground();
  }

  async clearCustomBackground(): Promise<void> {
    try {
      await removeCustomBackground();
    } catch {
      // Байты могли не сохраниться — важен только результат в состоянии.
    }
    this.current.background.kind = 'none';
    this.current.background.presetId = null;
    this.changed();
    this.releaseBackgroundUrl();
    this.backgroundUrl = null;
    this.apply();
  }

  async loadPresets(force = false): Promise<void> {
    if (!force && this.presets.length > 0) return;

    try {
      const items = await transport.backgroundsList();
      this.presets = items;

      const entries = await Promise.all(
        items.map(async (item) => {
          try {
            return [item.id, await transport.backgroundUrl(item.id)] as const;
          } catch {
            return [item.id, item.url] as const;
          }
        }),
      );
      this.presetUrls = Object.fromEntries(entries);
    } catch {
      // Список пресетов — украшение: без сети остаются локальные настройки.
    }
  }

  private async refreshBackground(): Promise<void> {
    const background = this.current.background;

    if (background.kind === 'none') {
      this.releaseBackgroundUrl();
      this.backgroundUrl = null;
      this.apply();
      return;
    }

    if (background.kind === 'custom') {
      try {
        const blob = await loadCustomBackground();
        if (this.current.background.kind !== 'custom') return;
        if (!blob) {
          this.releaseBackgroundUrl();
          this.backgroundUrl = null;
        } else {
          const url = await blobToDataUrl(blob);
          if (this.current.background.kind !== 'custom') return;
          this.setBackgroundUrl(url);
        }
      } catch {
        this.releaseBackgroundUrl();
        this.backgroundUrl = null;
      }
      this.apply();
      return;
    }

    const presetId = background.presetId;
    if (!presetId) {
      this.releaseBackgroundUrl();
      this.backgroundUrl = null;
      this.apply();
      return;
    }

    const cached = this.presetUrls[presetId];
    if (cached) {
      this.setBackgroundUrl(cached);
      this.apply();
      return;
    }

    try {
      const url = await transport.backgroundUrl(presetId);
      if (
        this.current.background.kind === 'preset' &&
        this.current.background.presetId === presetId
      ) {
        this.setBackgroundUrl(url);
        this.apply();
      }
    } catch {
      this.backgroundUrl = null;
      this.apply();
    }
  }

  private setBackgroundUrl(url: string): void {
    if (this.backgroundUrl === url) return;
    this.releaseBackgroundUrl();
    this.backgroundUrl = url;
  }

  private releaseBackgroundUrl(): void {
    if (this.backgroundUrl?.startsWith('blob:')) URL.revokeObjectURL(this.backgroundUrl);
  }

  // ── шрифт, радиус, плотность ────────────────────────────────────────────

  setFontFamily(family: string | null): void {
    this.current.font.family = family?.trim() ? family.trim().slice(0, 64) : null;
    this.changed();
  }

  setFontSize(size: number): void {
    this.current.font.size = Math.min(20, Math.max(12, Math.round(size)));
    this.changed();
  }

  setRadius(radius: number): void {
    this.current.radius = Math.min(24, Math.max(0, Math.round(radius)));
    this.changed();
  }

  setDensity(density: 'cozy' | 'compact'): void {
    this.current.density = density;
    this.changed();
  }

  // ── сохранение и синхронизация ──────────────────────────────────────────

  /** Планирует запись в localStorage (debounce 300 мс). */
  save(): void {
    if (this.saveTimer) window.clearTimeout(this.saveTimer);
    this.saveTimer = window.setTimeout(() => {
      this.saveTimer = undefined;
      this.writeLocal();
    }, SAVE_DEBOUNCE_MS);
  }

  private writeLocal(): void {
    try {
      const payload: StoredAppearance = {
        appearance: this.current,
        updated_at: this.updatedAt,
      };
      localStorage.setItem(STORAGE_KEY, JSON.stringify(payload));
    } catch {
      // Приватный режим/лимит: настройки живут до перезапуска.
    }
  }

  private readLocal(): void {
    try {
      const raw = localStorage.getItem(STORAGE_KEY);
      if (!raw) return;
      const parsed = JSON.parse(raw) as unknown;

      if (parsed && typeof parsed === 'object' && 'appearance' in parsed) {
        const stored = parsed as Partial<StoredAppearance>;
        this.current = normalizeAppearance(stored.appearance);
        this.updatedAt =
          typeof stored.updated_at === 'number' && Number.isFinite(stored.updated_at)
            ? stored.updated_at
            : 0;
      } else {
        this.current = normalizeAppearance(parsed);
      }
    } catch {
      // Битый JSON — остаются дефолты.
    }
  }

  /** Включает/выключает синхронизацию (по состоянию авторизации). */
  setSyncEnabled(enabled: boolean): void {
    this.canSync = enabled;
    if (!enabled) {
      if (this.pushTimer) window.clearTimeout(this.pushTimer);
      this.pushTimer = undefined;
    }
  }

  /** Вызывается после входа: сначала сервер, потом локальные правки. */
  async pull(): Promise<void> {
    if (!this.canSync || this.pulling) return;
    this.pulling = true;
    this.syncing = true;
    const revision = this.changeRevision;

    try {
      const envelope: AppearanceEnvelope = await transport.appearanceGet();
      const serverAt = Number(envelope?.updated_at) || 0;

      if (this.dirty || revision !== this.changeRevision) {
        // Есть неотправленные локальные правки — они важнее снимка сервера.
        this.pushNow();
      } else if (serverAt > this.updatedAt) {
        this.adopt(envelope);
      } else if (this.updatedAt > serverAt) {
        this.pushNow();
      }

      await this.refreshBackground();
    } catch {
      // Нет сети или сервер без эндпоинта — локальные настройки остаются.
    } finally {
      this.pulling = false;
      this.syncing = false;
    }
  }

  /** Отправляет снимок на сервер (debounce 1 с). */
  push(): void {
    if (!this.canSync) return;
    if (this.pushTimer) window.clearTimeout(this.pushTimer);
    this.pushTimer = window.setTimeout(() => {
      this.pushTimer = undefined;
      this.pushNow();
    }, PUSH_DEBOUNCE_MS);
  }

  private async pushNow(): Promise<void> {
    if (!this.canSync || this.pushing) return;
    this.pushing = true;
    const revision = this.changeRevision;

    try {
      const envelope = await transport.appearancePut(toWireAppearance(this.current));
      const serverAt = Number(envelope?.updated_at) || 0;

      if (revision === this.changeRevision) {
        // Серверное время становится базой сравнения: иначе расхождение
        // часов заставляло бы отправлять один и тот же снимок снова.
        if (serverAt > 0) this.updatedAt = serverAt;
        this.dirty = false;
        this.writeLocal();
      } else {
        this.push();
      }
    } catch {
      // Сеть недоступна: не сбрасываем локальные настройки, отправим позже.
    } finally {
      this.pushing = false;
    }
  }

  private adopt(envelope: AppearanceEnvelope): void {
    const next = normalizeAppearance(envelope.appearance);
    next.colors.accentText = contrastText(next.colors.accent);
    this.current = next;
    this.updatedAt = Number(envelope.updated_at) || this.updatedAt;
    this.dirty = false;
    this.writeLocal();
    this.apply();
  }

  private changed(): void {
    this.changeRevision += 1;
    this.dirty = true;
    this.updatedAt = Math.max(Date.now(), this.updatedAt + 1);
    this.apply();
    this.save();
    this.push();
  }
}

export const appearance = new AppearanceStore();
