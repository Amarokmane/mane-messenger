import type { UserDto } from './api-types';
import { chats } from './chats.svelte';
import { toAppError } from './ipc';
import { transport } from './transport';
import type { AppErrorBody } from './types';

export type ContactMode = 'search' | 'code';

const CODE_LENGTH = 6;
const SEARCH_DELAY = 300;

class ContactsStore {
  open = $state(false);
  mode = $state<ContactMode>('search');

  query = $state('');
  results = $state<UserDto[]>([]);
  searching = $state(false);
  searchError = $state<AppErrorBody | null>(null);

  code = $state('');
  resolving = $state(false);
  codeError = $state<AppErrorBody | null>(null);

  found = $state<UserDto | null>(null);
  opening = $state(false);
  openError = $state<AppErrorBody | null>(null);

  private timer: number | null = null;
  private seq = 0;
  /** Режим `@nick`: показываем только точное совпадение ника. */
  private exactNick: string | null = null;

  show(): void {
    this.reset();
    this.open = true;
  }

  close(): void {
    this.open = false;
    this.cancelSearch();
  }

  setMode(mode: ContactMode): void {
    if (this.mode === mode) return;
    this.mode = mode;
    this.found = null;
    this.openError = null;
    this.codeError = null;
  }

  setQuery(value: string): void {
    this.query = value;
    this.cancelSearch();
    this.seq += 1;

    const raw = value.trim();
    const query = raw.replace(/^@/, '');
    // `@nick` — точный ник без регистра, а не широкий поиск с первым результатом.
    this.exactNick = raw.startsWith('@') && query.length >= 2 ? query : null;

    if (query.length < 2) {
      this.results = [];
      this.searching = false;
      this.searchError = null;
      return;
    }

    this.timer = window.setTimeout(() => {
      this.timer = null;
      void this.search(query, this.exactNick);
    }, SEARCH_DELAY);
  }

  setCode(value: string): void {
    this.code = value
      .toUpperCase()
      .replace(/[^0-9A-Z]/g, '')
      .slice(0, CODE_LENGTH);
    this.codeError = null;
    this.found = null;
  }

  async resolve(): Promise<void> {
    if (this.resolving || this.code.length !== CODE_LENGTH) return;

    this.resolving = true;
    this.codeError = null;
    this.found = null;

    try {
      this.found = await transport.resolveContactCode(this.code);
    } catch (error) {
      this.codeError = toAppError(error);
    } finally {
      this.resolving = false;
    }
  }

  async write(user: UserDto): Promise<void> {
    if (this.opening) return;

    this.opening = true;
    this.openError = null;

    try {
      await chats.openWith(user);
      this.open = false;
      this.cancelSearch();
    } catch (error) {
      this.openError = toAppError(error);
    } finally {
      this.opening = false;
    }
  }

  private async search(query: string, exactNick: string | null = null): Promise<void> {
    this.seq += 1;
    const seq = this.seq;
    this.searching = true;
    this.searchError = null;

    try {
      const items = await transport.searchUsers(query);
      if (seq !== this.seq) return;

      if (exactNick) {
        const nick = exactNick.toLowerCase();
        this.results = items.filter(
          (user) => (user.username ?? '').toLowerCase() === nick,
        );
      } else {
        this.results = items;
      }
    } catch (error) {
      if (seq !== this.seq) return;
      this.results = [];
      this.searchError = toAppError(error);
    } finally {
      if (seq === this.seq) this.searching = false;
    }
  }

  private cancelSearch(): void {
    if (this.timer !== null) {
      window.clearTimeout(this.timer);
      this.timer = null;
    }
  }

  private reset(): void {
    this.cancelSearch();
    this.seq += 1;
    this.mode = 'search';
    this.query = '';
    this.results = [];
    this.searching = false;
    this.searchError = null;
    this.exactNick = null;
    this.code = '';
    this.resolving = false;
    this.codeError = null;
    this.found = null;
    this.opening = false;
    this.openError = null;
  }
}

export const contacts = new ContactsStore();
