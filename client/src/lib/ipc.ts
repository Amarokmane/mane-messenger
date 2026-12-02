import type { AppErrorBody } from './types';

interface TauriInternals {
  invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T>;
}

declare global {
  interface Window {
    __TAURI_INTERNALS__?: TauriInternals;
  }
}

export class IpcError extends Error implements AppErrorBody {
  code: string;
  request_id: string | null;

  constructor(code: string, message: string, request_id: string | null = null) {
    super(message);
    this.name = 'IpcError';
    this.code = code;
    this.request_id = request_id;
  }
}

function bridge(): TauriInternals | null {
  if (typeof window === 'undefined') return null;
  const internals = window.__TAURI_INTERNALS__;
  return internals && typeof internals.invoke === 'function' ? internals : null;
}

/** Выбор транспорта: в Tauri — команды Rust, иначе — HTTP/WebSocket. */
export function hasTauriBridge(): boolean {
  return bridge() !== null;
}

function parseBody(raw: unknown): AppErrorBody | null {
  let value: unknown = raw;

  if (typeof value === 'string') {
    try {
      value = JSON.parse(value);
    } catch {
      return null;
    }
  }

  if (!value || typeof value !== 'object') return null;

  if ('error' in value) {
    value = (value as { error: unknown }).error;
  }

  if (!value || typeof value !== 'object') return null;

  const body = value as Partial<AppErrorBody>;
  if (typeof body.code !== 'string' || typeof body.message !== 'string') return null;

  return {
    code: body.code,
    message: body.message,
    request_id: typeof body.request_id === 'string' ? body.request_id : null,
  };
}

/** Единственный путь UI к Rust-ядру. HTTP и токен живут только в Rust. */
export async function invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  const api = bridge();

  if (!api) {
    throw new IpcError('internal', 'Мост Tauri недоступен');
  }

  try {
    return await api.invoke<T>(cmd, args);
  } catch (raw) {
    const body = parseBody(raw);
    if (body) throw new IpcError(body.code, body.message, body.request_id);

    const message =
      raw instanceof Error
        ? raw.message
        : typeof raw === 'string' && raw.trim()
          ? raw
          : 'Ошибка приложения';
    throw new IpcError('internal', message);
  }
}

export function toAppError(error: unknown): AppErrorBody {
  if (error instanceof IpcError) {
    return {
      code: error.code,
      message: error.message,
      request_id: error.request_id,
    };
  }

  return {
    code: 'internal',
    message: error instanceof Error ? error.message : 'Ошибка приложения',
    request_id: null,
  };
}

export function errorText(error: AppErrorBody | null): string {
  if (!error) return '';

  switch (error.code) {
    case 'invalid_credentials':
      return 'Неверные данные';
    case 'account_disabled':
      return 'Аккаунт отключён';
    case 'account_deleted':
      return 'Аккаунт удалён';
    case 'unauthenticated':
      return 'Сессия истекла. Войдите снова';
    case 'registration_closed':
      return 'Регистрация закрыта';
    case 'invalid_signup_code':
    case 'invalid_invite':
      return 'Неверный код';
    case 'email_taken':
      return 'Этот email уже зарегистрирован';
    case 'username_taken':
      return 'Этот ник уже занят';
    case 'validation_failed':
      return 'Проверьте введённые данные';
    case 'too_many_attempts':
      return 'Слишком много попыток';
    case 'rate_limited':
      return 'Слишком часто';
    case 'network':
    case 'local.network':
      return 'Нет соединения с сервером';
    case 'local.transport':
      return 'Приложение запущено вне Tauri';
    default:
      return error.message || 'Ошибка приложения';
  }
}
