import { toAppError } from './ipc';
import { transport } from './transport';
import type { AppErrorBody, AuthConfig, User } from './types';

export type AuthState = 'checking' | 'guest' | 'authenticated';
export type AuthView = 'login' | 'register';

export interface RegisterInput {
  email: string;
  displayName: string;
  password: string;
  code?: string;
}

class AuthStore {
  state = $state<AuthState>('checking');
  user = $state<User | null>(null);
  config = $state<AuthConfig | null>(null);
  configLoading = $state(false);
  configError = $state<AppErrorBody | null>(null);
  error = $state<AppErrorBody | null>(null);
  busy = $state(false);
  view = $state<AuthView>('login');

  async restore(): Promise<void> {
    this.state = 'checking';
    this.error = null;

    try {
      const user = await transport.authRestore();
      this.user = user;
      this.state = user ? 'authenticated' : 'guest';
    } catch (error) {
      this.user = null;
      this.state = 'guest';
      this.error = toAppError(error);
    }

    if (this.state === 'guest') this.view = 'login';
  }

  async login(email: string, password: string): Promise<void> {
    if (this.busy) return;

    this.busy = true;
    this.error = null;

    try {
      this.user = await transport.authLogin(email.trim(), password);
      this.state = 'authenticated';
      this.view = 'login';
    } catch (error) {
      this.error = toAppError(error);
    } finally {
      this.busy = false;
    }
  }

  async register(input: RegisterInput): Promise<void> {
    if (this.busy) return;

    this.busy = true;
    this.error = null;

    try {
      this.user = await transport.authRegister(input);
      this.state = 'authenticated';
      this.view = 'login';
    } catch (error) {
      this.error = toAppError(error);
    } finally {
      this.busy = false;
    }
  }

  async loadConfig(): Promise<void> {
    this.configLoading = true;
    this.configError = null;

    try {
      this.config = await transport.authConfig();
    } catch (error) {
      this.config = null;
      this.configError = toAppError(error);
    } finally {
      this.configLoading = false;
    }
  }

  async logout(): Promise<void> {
    if (this.busy) return;

    this.busy = true;

    try {
      await transport.authLogout();
    } catch {
      // Локальный выход важнее сетевой ошибки: Rust чистит keyring сам.
    } finally {
      this.user = null;
      this.state = 'guest';
      this.error = null;
      this.config = null;
      this.configError = null;
      this.busy = false;
      this.view = 'login';
    }
  }

  clearError(): void {
    this.error = null;
  }

  /**
   * Обновление своего профиля по фокусу окна. Ошибки молчаливые:
   * неудачный `me` не должен выбивать из интерфейса.
   */
  async refresh(): Promise<void> {
    if (this.state !== 'authenticated' || this.busy) return;

    try {
      const user = await transport.authMe();
      if (user) this.user = user;
    } catch {
      // Сеть пропала — оставляем текущего пользователя.
    }
  }

  /** Новый `avatar_url` после загрузки: профиль и шапка обновляются сразу. */
  setAvatar(url: string | null): void {
    if (!this.user) return;
    this.user = { ...this.user, avatar_url: url };
  }

  setView(view: AuthView): void {
    this.view = view;
    this.error = null;

    if (view === 'register') {
      this.config = null;
      this.configError = null;
    }
  }
}

export const auth = new AuthStore();
