import { listen } from '@tauri-apps/api/event';
import type { DownloadEvent, Update } from '@tauri-apps/plugin-updater';
import { hasTauriBridge, invoke } from './ipc';

export type UpdateState =
  | 'idle'
  | 'checking'
  | 'current'
  | 'available'
  | 'downloading'
  | 'ready'
  | 'error';

export interface AndroidUpdate {
  version: string;
  versionCode: number;
  url: string;
  sha256: string;
  size: number;
  notes?: string | null;
}

export type UpdateChannel = 'stable' | 'beta';

const STORAGE_KEY = 'mm.updates';
const CHANNEL_KEY = 'mm.updates.channel';
/** Как часто проверяем обновления, пока приложение открыто. */
const CHECK_INTERVAL_MS = 15 * 60 * 1000;
/** Не чаще одной проверки за этот интервал — защита от дребезга фокуса. */
const MIN_CHECK_GAP_MS = 5 * 60 * 1000;
/** Пауза перед самостоятельным перезапуском: даём установщику отпустить файлы. */
const RELAUNCH_DELAY_MS = 800;

interface StoredPrefs {
  /** Время последней проверки (мс). */
  lastCheck: number;
  /** Версия формата: устаревшее поле автопроверки в старых записях игнорируется. */
  v?: number;
}

/** Версия формата настроек обновлений. */
const PREFS_VERSION = 2;

function readPrefs(): StoredPrefs {
  const fallback: StoredPrefs = { lastCheck: 0, v: PREFS_VERSION };
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return fallback;
    const value: unknown = JSON.parse(raw);
    // Старый формат читаем только ради `lastCheck`, остальное игнорируем.
    if (!value || typeof value !== 'object') return fallback;
    const prefs = value as Partial<StoredPrefs>;
    return {
      lastCheck: typeof prefs.lastCheck === 'number' ? prefs.lastCheck : 0,
      v: PREFS_VERSION,
    };
  } catch {
    return fallback;
  }
}

function readChannel(): UpdateChannel {
  try {
    return localStorage.getItem(CHANNEL_KEY) === 'beta' ? 'beta' : 'stable';
  } catch {
    return 'stable';
  }
}

/** Сравнение версий без semver-библиотеки: только числовые части. */
function isNewer(candidate: string, current: string): boolean {
  const parse = (version: string): number[] =>
    version
      .trim()
      .replace(/^v/i, '')
      .split('-')[0]
      .split('.')
      .map((part) => {
        const value = Number.parseInt(part, 10);
        return Number.isFinite(value) ? value : 0;
      });

  const next = parse(candidate);
  const prev = parse(current);
  const length = Math.max(next.length, prev.length);
  for (let index = 0; index < length; index += 1) {
    const a = next[index] ?? 0;
    const b = prev[index] ?? 0;
    if (a !== b) return a > b;
  }
  return false;
}

function errorMessage(error: unknown, fallback = 'не удалось проверить обновления'): string {
  if (error instanceof Error && error.message) return error.message;
  if (typeof error === 'string' && error) return error;
  return fallback;
}

class UpdatesStore {
  state = $state<UpdateState>('idle');
  readonly version = __APP_VERSION__;
  readonly build = __APP_BUILD__;
  readonly android =
    typeof navigator !== 'undefined' && /Android/i.test(navigator.userAgent);
  channel = $state<UpdateChannel>(readChannel());
  availableVersion = $state<string | null>(null);
  notes = $state<string | null>(null);
  progress = $state(0);
  error = $state<string | null>(null);
  lastCheck = $state(0);

  private pending: Update | null = null;
  private pendingAndroid: AndroidUpdate | null = null;
  private androidPath: string | null = null;
  private relaunchTimer: ReturnType<typeof setTimeout> | null = null;

  constructor() {
    const prefs = readPrefs();
    this.lastCheck = prefs.lastCheck;
  }

  get canInstall(): boolean {
    return this.android && this.pendingAndroid !== null && this.state !== 'downloading';
  }

  setChannel(channel: UpdateChannel): void {
    this.channel = channel;
    try {
      localStorage.setItem(CHANNEL_KEY, channel);
    } catch {
      // приватный режим — канал останется только в памяти
    }
    this.availableVersion = null;
    this.notes = null;
    this.pendingAndroid = null;
    this.androidPath = null;
  }

  /**
   * Проверка обновлений. В браузере недоступна: возвращает `unsupported`.
   * `silent` — тихая автопроверка: ошибка не попадает в UI.
   */
  async check(silent = false): Promise<'unsupported' | UpdateState> {
    if (!hasTauriBridge()) return 'unsupported';
    if (this.state === 'checking' || this.state === 'downloading') return this.state;
    if (this.android) return this.checkAndroid(silent);

    this.state = 'checking';
    this.error = null;

    try {
      const { check } = await import('@tauri-apps/plugin-updater');
      const update = await check();

      this.lastCheck = Date.now();
      this.persist();

      if (!update || !isNewer(update.version, this.version)) {
        if (update) await update.close();
        await this.releasePending();
        this.availableVersion = null;
        this.notes = null;
        this.progress = 0;
        this.state = 'current';
        return this.state;
      }

      await this.releasePending();
      this.pending = update;
      this.availableVersion = update.version;
      this.notes = update.body?.trim() || null;
      this.progress = 0;
      this.state = 'available';
      return this.state;
    } catch (error) {
      this.state = silent ? 'idle' : 'error';
      if (!silent) this.error = errorMessage(error);
      return this.state;
    }
  }

  private async checkAndroid(silent: boolean): Promise<UpdateState> {
    this.state = 'checking';
    this.error = null;

    try {
      const update = await invoke<AndroidUpdate | null>('android_update_check', {
        currentVersion: this.version,
        channel: this.channel,
      });

      this.lastCheck = Date.now();
      this.persist();
      this.androidPath = null;

      if (!update) {
        this.pendingAndroid = null;
        this.availableVersion = null;
        this.notes = null;
        this.progress = 0;
        this.state = 'current';
        return this.state;
      }

      this.pendingAndroid = update;
      this.availableVersion = update.version;
      this.notes = update.notes?.trim() || null;
      this.progress = 0;
      this.state = 'available';
      return this.state;
    } catch (error) {
      this.state = silent ? 'idle' : 'error';
      if (!silent) {
        this.error = errorMessage(error, 'не удалось проверить обновления Android');
      }
      return this.state;
    }
  }

  private async installAndroid(): Promise<void> {
    const update = this.pendingAndroid;
    if (!update || this.state === 'downloading') return;

    this.state = 'downloading';
    this.error = null;
    this.progress = 0;

    let unlisten: (() => void) | null = null;
    try {
      unlisten = await listen<{ received: number; total: number }>(
        'android-update:progress',
        (event) => {
          const { received, total } = event.payload;
          this.progress =
            total > 0 ? Math.min(99, Math.round((received / total) * 100)) : 0;
        },
      );

      const path =
        this.androidPath ??
        (await invoke<string>('android_update_download', { update }));
      this.androidPath = path;
      this.progress = 100;

      await invoke('android_update_install', { path });
      this.state = 'ready';
    } catch (error) {
      const text = errorMessage(error, 'не удалось установить обновление');
      this.error = /install_permission/.test(text)
        ? 'Разрешите установку из этого источника и повторите'
        : text;
      this.state = 'error';
    } finally {
      unlisten?.();
    }
  }

  /** Скачивание и установка найденного обновления. */
  async install(): Promise<void> {
    if (!hasTauriBridge()) return;
    if (this.android) {
      await this.installAndroid();
      return;
    }
    if (!this.pending) return;

    this.state = 'downloading';
    this.error = null;
    this.progress = 0;

    let total = 0;
    let received = 0;

    const onEvent = (event: DownloadEvent): void => {
      if (event.event === 'Started') {
        total = event.data.contentLength ?? 0;
        received = 0;
      } else if (event.event === 'Progress') {
        received += event.data.chunkLength;
        if (total > 0) {
          this.progress = Math.min(99, Math.round((received / total) * 100));
        }
      } else {
        this.progress = 100;
      }
    };

    try {
      // На Windows установщик завершает процесс сразу после запуска, а MSI
      // `AUTOLAUNCHAPP` на практике не поднимает приложение. Поэтому заранее
      // запускаем скрытый помощник, который дождётся установки и откроет
      // новую версию. Если помощник недоступен — просим это сделать установщик.
      let helper = false;
      try {
        const { invoke } = await import('@tauri-apps/api/core');
        helper = await invoke<boolean>('prepare_update_restart');
      } catch {
        helper = false;
      }

      await this.pending.downloadAndInstall(onEvent, {
        restartAfterInstall: !helper,
      });
      // Сюда доходим только если платформа не завершила процесс сама.
      this.pending = null;
      this.progress = 100;
      this.state = 'ready';
      this.scheduleRelaunch();
    } catch (error) {
      this.error = errorMessage(error);
      this.state = 'error';
    }
  }

  /** Перезапуск приложения после установки. */
  async relaunch(): Promise<void> {
    if (!hasTauriBridge() || this.android) return;
    this.cancelRelaunch();
    try {
      const { relaunch } = await import('@tauri-apps/plugin-process');
      await relaunch();
    } catch (error) {
      // Кнопка «Перезапустить» остаётся доступной как запасной путь.
      this.error = errorMessage(error, 'не удалось перезапустить приложение');
      this.state = 'ready';
    }
  }

  /** Самостоятельный перезапуск: установщик уже отпустил файлы. */
  private scheduleRelaunch(): void {
    this.cancelRelaunch();
    this.relaunchTimer = setTimeout(() => {
      this.relaunchTimer = null;
      void this.relaunch();
    }, RELAUNCH_DELAY_MS);
  }

  private cancelRelaunch(): void {
    if (this.relaunchTimer !== null) {
      clearTimeout(this.relaunchTimer);
      this.relaunchTimer = null;
    }
  }

  /** Тихая проверка: не чаще раза в сутки. */
  async checkIfDue(): Promise<void> {
    if (!hasTauriBridge() || import.meta.env.DEV) return;
    if (Date.now() - this.lastCheck < MIN_CHECK_GAP_MS) return;
    await this.check(true);
  }

  /** Проверка при возврате в окно: показывает баннер, если есть обновление. */
  async checkOnResume(): Promise<void> {
    if (document.hidden) return;
    await this.checkIfDue();
  }

  /**
   * Проверка при запуске приложения: без ограничения по времени.
   * Если обновление есть — сразу скачиваем, ставим и перезапускаемся.
   * `dev` пропускаем, чтобы не перезапускать рабочий стенд из-под HMR.
   */
  async autoUpdateOnStart(): Promise<void> {
    if (!hasTauriBridge() || import.meta.env.DEV) return;

    const state = await this.check(true);
    if (state === 'available' && !this.android) await this.install();
  }

  /**
   * Фоновая проверка для долго живущего окна.
   * Если окно скрыто — можно спокойно установить и перезапуститься;
   * если открыто — только проверяем и показываем баннер.
   */
  startPeriodicCheck(): () => void {
    if (!hasTauriBridge() || import.meta.env.DEV) return () => {};
    const timer = setInterval(() => {
      if (document.hidden) void this.autoUpdateHidden();
      else void this.checkIfDue();
    }, CHECK_INTERVAL_MS);
    return () => clearInterval(timer);
  }

  private async autoUpdateHidden(): Promise<void> {
    if (Date.now() - this.lastCheck < MIN_CHECK_GAP_MS) return;
    const state = await this.check(true);
    if (state === 'available' && !this.android) await this.install();
  }

  private async releasePending(): Promise<void> {
    const pending = this.pending;
    this.pending = null;
    if (!pending) return;
    try {
      await pending.close();
    } catch {
      // Ресурс уже освобождён или установка его поглотила.
    }
  }

  private persist(): void {
    try {
      const prefs: StoredPrefs = {
        lastCheck: this.lastCheck,
        v: PREFS_VERSION,
      };
      localStorage.setItem(STORAGE_KEY, JSON.stringify(prefs));
    } catch {
      // localStorage недоступен — настройка живёт до перезапуска.
    }
  }
}

export const updates = new UpdatesStore();
