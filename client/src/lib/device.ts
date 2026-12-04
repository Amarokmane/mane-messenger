import { hasTauriBridge } from './ipc';

/**
 * M23 «Устройства и сессии»: стабильный id и человекочитаемое имя.
 *
 * id живёт в localStorage, чтобы сервер узнавал то же устройство между
 * входами. Имя собирается из платформы и среды: в Tauri — ОС, в браузере —
 * движок, как в примерах контракта («Windows · приложение», «Chrome · веб»).
 */

const DEVICE_ID_KEY = 'mane.device.id';

/** Что отправляется в `device_id`/`device_name` при входе и регистрации. */
export interface DeviceInfo {
  id: string;
  name: string;
}

function fallbackId(): string {
  return `dev-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 12)}`;
}

function createUuid(): string {
  const cryptoApi = globalThis.crypto;

  if (cryptoApi && typeof cryptoApi.randomUUID === 'function') {
    return cryptoApi.randomUUID();
  }

  return fallbackId();
}

/** UUID устройства: генерируется один раз и переиспользуется. */
export function getDeviceId(): string {
  try {
    const saved = localStorage.getItem(DEVICE_ID_KEY);
    if (saved && saved.trim()) return saved.trim();

    const created = createUuid();
    localStorage.setItem(DEVICE_ID_KEY, created);
    return created;
  } catch {
    // Приватный режим/запрет storage: id живёт до перезагрузки страницы.
    return createUuid();
  }
}

function platformLabel(): string {
  const ua = typeof navigator === 'undefined' ? '' : navigator.userAgent;

  if (/Windows/i.test(ua)) return 'Windows';
  if (/Android/i.test(ua)) return 'Android';
  if (/iPhone|iPad|iPod/i.test(ua)) return 'iOS';
  if (/Mac OS X|Macintosh/i.test(ua)) return 'macOS';
  if (/CrOS/i.test(ua)) return 'ChromeOS';
  if (/Linux/i.test(ua)) return 'Linux';

  return 'Неизвестная платформа';
}

function browserLabel(): string {
  const ua = typeof navigator === 'undefined' ? '' : navigator.userAgent;

  if (/Edg\//i.test(ua)) return 'Edge';
  if (/OPR\/|Opera/i.test(ua)) return 'Opera';
  if (/YaBrowser/i.test(ua)) return 'Яндекс';
  if (/Firefox\//i.test(ua)) return 'Firefox';
  if (/Chrome\//i.test(ua)) return 'Chrome';
  if (/Safari\//i.test(ua)) return 'Safari';

  return 'Браузер';
}

/** «Windows · приложение» в Tauri, «Chrome · веб» в браузере. */
export function getDeviceName(): string {
  if (hasTauriBridge()) return `${platformLabel()} · приложение`;

  return `${browserLabel()} · веб`;
}

export function getDeviceInfo(): DeviceInfo {
  return { id: getDeviceId(), name: getDeviceName() };
}
