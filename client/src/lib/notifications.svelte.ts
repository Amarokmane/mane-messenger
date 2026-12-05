import { listen } from '@tauri-apps/api/event';
import { hasTauriBridge, invoke } from './ipc';

export type NotificationPermissionState = 'default' | 'granted' | 'denied' | 'unsupported';

export interface NotifyOptions {
  title: string;
  body: string;
  /** Ключ дедупликации и адрес клика: id сообщения или беседы. */
  key?: string;
  /** Клик по уведомлению: фокус окна и переход к беседе. */
  onClick?: () => void;
}

interface StoredNotifications {
  enabled: boolean;
  sound: boolean;
}

const STORAGE_KEY = 'mm.notifications';
/** Событие Rust-ядра: пользователь нажал на системный тост. */
const ACTION_EVENT = 'notification-action';
/** Тихо и коротко: сигнал не должен перекрывать системные звуки. */
const TONE_HZ = 880;
const TONE_MS = 60;
const TONE_GAIN = 0.03;
const SEEN_LIMIT = 50;

function browserPermission(): NotificationPermissionState {
  if (typeof Notification === 'undefined') return 'unsupported';
  return Notification.permission;
}

class NotificationsStore {
  /** По умолчанию выключены: разрешение не запрашивается без действия пользователя. */
  enabled = $state(false);
  sound = $state(true);
  permission = $state<NotificationPermissionState>('default');

  private actions = new Map<string, () => void>();
  private seen = new Set<string>();
  private seenOrder: string[] = [];
  private audio: AudioContext | null = null;
  private unlisten: (() => void) | null = null;
  private listening = false;

  constructor() {
    this.restore();
    this.permission = hasTauriBridge() ? 'default' : browserPermission();
  }

  /** Вызывается один раз при монтировании приложения. */
  init(): void {
    if (!hasTauriBridge()) {
      this.permission = browserPermission();
      return;
    }

    void this.refreshPermission();

    if (this.listening) return;
    this.listening = true;
    void listen<string>(ACTION_EVENT, (event) => this.runAction(event.payload))
      .then((unlisten) => {
        this.unlisten = unlisten;
      })
      .catch(() => {
        this.listening = false;
      });
  }

  /** Отписка от событий ядра; нужна только при перезапуске приложения. */
  dispose(): void {
    this.unlisten?.();
    this.unlisten = null;
    this.listening = false;
  }

  /**
   * Запрашивает разрешение. Вызывается только из обработчика тумблера,
   * чтобы браузер видел жест пользователя.
   */  async ensurePermission(): Promise<NotificationPermissionState> {
    if (hasTauriBridge()) {
      await this.refreshPermission();
      if (this.permission === 'granted' || this.permission === 'unsupported') {
        return this.permission;
      }

      try {
        const state = await invoke<string>('plugin:notification|request_permission');
        this.permission = state === 'granted' ? 'granted' : state === 'denied' ? 'denied' : 'default';
      } catch {
        this.permission = 'unsupported';
      }
      return this.permission;
    }

    if (typeof Notification === 'undefined') {
      this.permission = 'unsupported';
      return this.permission;
    }

    if (Notification.permission !== 'default') {
      this.permission = Notification.permission;
      return this.permission;
    }

    try {
      this.permission = await Notification.requestPermission();
    } catch {
      this.permission = 'denied';
    }
    return this.permission;
  }

  async setEnabled(value: boolean): Promise<void> {
    this.enabled = value;
    this.persist();

    if (!value) {
      this.actions.clear();
      return;
    }

    await this.ensurePermission();
  }

  setSound(value: boolean): void {
    this.sound = value;
    this.persist();
  }

  /** Проверка из настроек: не зависит от фокуса окна. */
  test(): void {
    this.notify({
      title: 'Mane Messenger',
      body: 'Проверка уведомлений',
      key: `test-${Date.now()}`,
    });
  }

  /** Показывает уведомление, если они включены; звук — по настройке. */
  notify(options: NotifyOptions): void {
    if (!this.enabled) return;

    if (options.key) {
      if (this.seen.has(options.key)) return;
      this.remember(options.key);
      if (options.onClick) this.actions.set(options.key, options.onClick);
    }

    this.beep();

    if (hasTauriBridge()) {
      void this.notifyTauri(options);
      return;
    }

    this.notifyBrowser(options);
  }

  private async refreshPermission(): Promise<void> {
    try {
      const granted = await invoke<boolean | null>('plugin:notification|is_permission_granted');
      this.permission = granted === true ? 'granted' : granted === false ? 'denied' : 'default';
    } catch {
      this.permission = 'unsupported';
    }
  }

  private async notifyTauri(options: NotifyOptions): Promise<void> {
    try {
      await invoke('plugin:notification|notify', {
        options: {
          title: options.title,
          body: options.body,
          icon: 'ic_notification',
          extra: options.key ? { actionKey: options.key } : {},
        },
      });
    } catch {
      // Тост не показался (система запретила): сообщение всё равно в списке.
      if (options.key) this.actions.delete(options.key);
    }
  }

  private notifyBrowser(options: NotifyOptions): void {
    if (typeof Notification === 'undefined' || Notification.permission !== 'granted') return;

    try {
      const notification = new Notification(options.title, {
        body: options.body,
        tag: options.key,
        // Звук даёт WebAudio: не дублируем системный сигнал.
        silent: true,
      });

      notification.onclick = () => {
        window.focus();
        options.onClick?.();
        notification.close();
      };
    } catch {
      // Уведомление не создалось — остаётся список бесед.
    }
  }

  private runAction(key: string): void {
    if (!key) return;
    const action = this.actions.get(key);
    this.actions.delete(key);
    action?.();
  }

  /** Короткий тихий тон без файлов: 60 мс, синус, громкость 3%. */
  private beep(): void {
    if (!this.sound) return;

    try {
      if (typeof AudioContext === 'undefined') return;
      this.audio ??= new AudioContext();

      const ctx = this.audio;
      if (ctx.state === 'suspended') void ctx.resume();

      const start = ctx.currentTime;
      const end = start + TONE_MS / 1000;
      const oscillator = ctx.createOscillator();
      const gain = ctx.createGain();

      oscillator.type = 'sine';
      oscillator.frequency.value = TONE_HZ;
      gain.gain.setValueAtTime(0, start);
      gain.gain.linearRampToValueAtTime(TONE_GAIN, start + 0.01);
      gain.gain.linearRampToValueAtTime(0, end);

      oscillator.connect(gain).connect(ctx.destination);
      oscillator.start(start);
      oscillator.stop(end + 0.02);
    } catch {
      // Звук не критичен: уведомление показывается и без него.
    }
  }

  private remember(key: string): void {
    this.seen.add(key);
    this.seenOrder.push(key);

    while (this.seenOrder.length > SEEN_LIMIT) {
      const oldest = this.seenOrder.shift();
      if (oldest === undefined) continue;
      this.seen.delete(oldest);
      this.actions.delete(oldest);
    }
  }

  private restore(): void {
    try {
      const raw = localStorage.getItem(STORAGE_KEY);
      if (!raw) return;

      const parsed = JSON.parse(raw) as Partial<StoredNotifications>;
      if (typeof parsed.enabled === 'boolean') this.enabled = parsed.enabled;
      if (typeof parsed.sound === 'boolean') this.sound = parsed.sound;
    } catch {
      // Повреждённая настройка — значения по умолчанию.
    }
  }

  private persist(): void {
    try {
      const state: StoredNotifications = { enabled: this.enabled, sound: this.sound };
      localStorage.setItem(STORAGE_KEY, JSON.stringify(state));
    } catch {
      // Настройка не сохранилась — действует до перезапуска.
    }
  }
}

export const notifications = new NotificationsStore();
