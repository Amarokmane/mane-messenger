import type { PushConfig, PushSubscriptionInput } from './api-types';
import { hasTauriBridge } from './ipc';
import { transport } from './transport';

/**
 * Web Push веб-клиента (контракт §5). В Tauri не используется:
 * там уведомления нативные, а состояние всегда `unsupported`.
 */
export type PushState = 'unsupported' | 'blocked' | 'off' | 'subscribing' | 'on' | 'error';

const SW_URL = '/sw.js';
const SW_SCOPE = '/';

function isSupported(): boolean {
  return (
    typeof window !== 'undefined' &&
    typeof navigator !== 'undefined' &&
    'serviceWorker' in navigator &&
    'PushManager' in window &&
    typeof Notification !== 'undefined'
  );
}

/** base64url VAPID-ключа → байты для `applicationServerKey`. */
function urlBase64ToUint8Array(value: string): Uint8Array<ArrayBuffer> {
  const padding = '='.repeat((4 - (value.length % 4)) % 4);
  const base64 = (value + padding).replace(/-/g, '+').replace(/_/g, '/');
  const raw = atob(base64);
  const bytes = new Uint8Array(raw.length);

  for (let index = 0; index < raw.length; index += 1) {
    bytes[index] = raw.charCodeAt(index);
  }

  return bytes;
}

function errorText(error: unknown): string {
  const code = (error as { code?: unknown } | null)?.code;
  if (code === 'push_unavailable') return 'Push временно недоступен';

  const message = error instanceof Error ? error.message : '';
  if (/503|push_unavailable/i.test(message)) return 'Push временно недоступен';

  return message || 'Не удалось подключить push';
}

class PushStore {
  state = $state<PushState>('off');
  config = $state<PushConfig | null>(null);
  error = $state<string | null>(null);
  busy = $state(false);
  /** Конфиг запрошен хотя бы раз: до этого тумблер выглядит нейтрально. */
  loaded = $state(false);

  get supported(): boolean {
    return !hasTauriBridge() && isSupported();
  }

  get active(): boolean {
    return this.state === 'on';
  }

  get statusText(): string {
    switch (this.state) {
      case 'unsupported':
        return 'Push недоступен в этом браузере';
      case 'blocked':
        return 'Разрешение отклонено — включите уведомления в настройках браузера';
      case 'subscribing':
        return 'Подключаем…';
      case 'on':
        return 'Включён на этом устройстве';
      case 'error':
        return this.error ?? 'Не удалось подключить push';
      default:
        return this.error ?? 'Выключен';
    }
  }

  /** Конфиг сервера и текущая подписка браузера. */
  async load(): Promise<void> {
    this.loaded = true;

    if (!this.supported) {
      this.state = 'unsupported';
      return;
    }

    this.error = null;

    try {
      this.config = await transport.pushConfig();
    } catch (error) {
      this.config = null;
      this.state = 'error';
      this.error = errorText(error);
      return;
    }

    if (!this.config.enabled || !this.config.public_key) {
      this.state = 'off';
      this.error = 'Push не настроен на сервере';
      return;
    }

    if (Notification.permission === 'denied') {
      this.state = 'blocked';
      return;
    }

    try {
      const registration = await navigator.serviceWorker.getRegistration();
      const subscription = await registration?.pushManager.getSubscription();
      this.state = subscription ? 'on' : 'off';
    } catch {
      this.state = 'off';
    }
  }

  /** Жест пользователя: разрешение, подписка браузера, регистрация на сервере. */
  async enable(): Promise<void> {
    if (!this.supported || this.busy) {
      if (!this.supported) this.state = 'unsupported';
      return;
    }

    this.busy = true;
    this.error = null;

    try {
      if (!this.config) await this.load();

      const config = this.config;

      if (!config?.enabled || !config.public_key) {
        this.state = 'error';
        this.error = 'Push не настроен на сервере';
        return;
      }

      this.state = 'subscribing';

      const permission =
        Notification.permission === 'granted'
          ? 'granted'
          : await Notification.requestPermission();

      if (permission !== 'granted') {
        if (permission === 'denied') {
          this.state = 'blocked';
          this.error = 'Разрешение отклонено';
        } else {
          this.state = 'off';
        }
        return;
      }

      const registration = await this.register();
      const existing = await registration.pushManager.getSubscription();
      const subscription =
        existing ??
        (await registration.pushManager.subscribe({
          userVisibleOnly: true,
          applicationServerKey: urlBase64ToUint8Array(config.public_key),
        }));

      const json = subscription.toJSON();
      const endpoint = json.endpoint ?? subscription.endpoint;
      const keys = json.keys ?? {};

      if (!endpoint || !keys.p256dh || !keys.auth) {
        throw new Error('Браузер не вернул ключи подписки');
      }

      const input: PushSubscriptionInput = {
        endpoint,
        p256dh: keys.p256dh,
        auth: keys.auth,
        ua: navigator.userAgent.slice(0, 200),
      };

      await transport.pushSubscribe(input);
      this.state = 'on';
    } catch (error) {
      this.state = 'error';
      this.error = errorText(error);
    } finally {
      this.busy = false;
    }
  }

  /** Локальная и серверная отписка; серверная ошибка не мешает локальной. */
  async disable(): Promise<void> {
    if (this.busy) return;

    if (!this.supported) {
      this.state = 'unsupported';
      return;
    }

    this.busy = true;
    this.error = null;

    try {
      const registration = await navigator.serviceWorker.getRegistration();
      const subscription = await registration?.pushManager.getSubscription();

      if (subscription) {
        try {
          await transport.pushUnsubscribe(subscription.endpoint);
        } catch {
          // Подписка на сервере могла уже исчезнуть — локально отписываемся всё равно.
        }

        await subscription.unsubscribe();
      }

      this.state = 'off';
    } catch (error) {
      this.state = 'error';
      this.error = errorText(error);
    } finally {
      this.busy = false;
    }
  }

  /** Тестовое уведомление на свои подписки. `false` — показана ошибка. */
  async test(): Promise<boolean> {
    this.error = null;

    try {
      await transport.pushTest();
      return true;
    } catch (error) {
      this.error = errorText(error);
      return false;
    }
  }

  private async register(): Promise<ServiceWorkerRegistration> {
    await navigator.serviceWorker.register(SW_URL, { scope: SW_SCOPE });
    return navigator.serviceWorker.ready;
  }
}

export const push = new PushStore();
