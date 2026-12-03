import type { DownloadEvent, Update } from '@tauri-apps/plugin-updater';
import { hasTauriBridge } from './ipc';

export type UpdateState =
  | 'idle'
  | 'checking'
  | 'current'
  | 'available'
  | 'downloading'
  | 'ready'
  | 'error';

const STORAGE_KEY = 'mm.updates';
/** Тихая автопроверка не чаще раза в сутки. */
const CHECK_INTERVAL_MS = 24 * 60 * 60 * 1000;
/** Пауза перед самостоятельным перезапуском: даём установщику отпустить файлы. */
const RELAUNCH_DELAY_MS = 800;

interface StoredPrefs {
  autoCheck: boolean;
  lastCheck: number;
}

function readPrefs(): StoredPrefs {
  const fallback: StoredPrefs = { autoCheck: false, lastCheck: 0 };
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return fallback;
    const value: unknown = JSON.parse(raw);
    // Старый формат — просто флаг автопроверки.
    if (typeof value === 'boolean') return { autoCheck: value, lastCheck: 0 };
    if (!value || typeof value !== 'object') return fallback;
    const prefs = value as Partial<StoredPrefs>;
    return {
      autoCheck: prefs.autoCheck === true,
      lastCheck: typeof prefs.lastCheck === 'number' ? prefs.lastCheck : 0,
    };
  } catch {
    return fallback;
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
  availableVersion = $state<string | null>(null);
  notes = $state<string | null>(null);
  progress = $state(0);
  error = $state<string | null>(null);
  autoCheck = $state(false);
  lastCheck = $state(0);

  private pending: Update | null = null;
  private relaunchTimer: ReturnType<typeof setTimeout> | null = null;

  constructor() {
    const prefs = readPrefs();
    this.autoCheck = prefs.autoCheck;
    this.lastCheck = prefs.lastCheck;
  }

  setAutoCheck(value: boolean): void {
    this.autoCheck = value;
    this.persist();
  }

  /**
   * Проверка обновлений. В браузере недоступна: возвращает `unsupported`.
   * `silent` — тихая автопроверка: ошибка не попадает в UI.
   */
  async check(silent = false): Promise<'unsupported' | UpdateState> {
    if (!hasTauriBridge()) return 'unsupported';
    if (this.state === 'checking' || this.state === 'downloading') return this.state;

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

  /** Скачивание и установка найденного обновления. */
  async install(): Promise<void> {
    if (!hasTauriBridge() || !this.pending) return;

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
      // Установщик не перезапускает приложение сам: на Windows он завершает
      // процесс, но не поднимает его обратно. Перезапуск делаем из JS.
      await this.pending.downloadAndInstall(onEvent, { restartAfterInstall: false });
      // Пакет установлен, ресурс обновления больше не нужен.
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
    if (!hasTauriBridge()) return;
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

  /** Тихая проверка при старте: только если включена и прошли сутки. */
  async autoCheckIfDue(): Promise<void> {
    if (!hasTauriBridge() || !this.autoCheck) return;
    if (Date.now() - this.lastCheck < CHECK_INTERVAL_MS) return;
    await this.check(true);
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
      const prefs: StoredPrefs = { autoCheck: this.autoCheck, lastCheck: this.lastCheck };
      localStorage.setItem(STORAGE_KEY, JSON.stringify(prefs));
    } catch {
      // localStorage недоступен — настройка живёт до перезапуска.
    }
  }
}

export const updates = new UpdatesStore();
