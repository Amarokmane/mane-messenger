import type { ConnectionState } from './api-types';
import { toAppError } from './ipc';
import type { AppErrorBody } from './types';

export type BannerState = 'online' | 'reconnecting' | 'offline';

const NETWORK_CODES = new Set(['local.network', 'local.transport', 'local.no_session']);

/** Состояние соединения для баннера. Источник — события ядра и ошибки команд. */
class ConnectionStore {
  state = $state<BannerState>('online');
  /** Пока идёт первое рукопожатие — «Синхронизация…», без тревоги. */
  connecting = $state(false);
  lastError = $state<AppErrorBody | null>(null);

  get visible(): boolean {
    return this.state !== 'online' || this.connecting;
  }

  get warning(): boolean {
    return this.state === 'reconnecting' || this.connecting;
  }

  fromCore(state: ConnectionState): void {
    if (state === 'disconnected') {
      this.offline();
      return;
    }

    if (state === 'connecting') {
      this.connecting = true;
      this.state = 'online';
      return;
    }

    this.connecting = false;
    this.state = state === 'offline' ? 'offline' : state === 'reconnecting' ? 'reconnecting' : 'online';
    if (this.state === 'online') this.lastError = null;
  }

  start(): void {
    this.connecting = true;
    this.state = 'online';
    this.lastError = null;
  }

  online(): void {
    this.connecting = false;
    this.state = 'online';
    this.lastError = null;
  }

  noteError(error: unknown): void {
    const body = toAppError(error);
    this.lastError = body;

    if (NETWORK_CODES.has(body.code)) {
      this.connecting = false;
      this.state = 'reconnecting';
    }
  }

  failed(): void {
    this.connecting = false;
    this.state = 'offline';
  }

  offline(): void {
    this.connecting = false;
    this.state = 'offline';
  }
}

export const connection = new ConnectionStore();
