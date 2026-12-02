import type { ResolvedTheme, ThemeMode } from './types';

const STORAGE_KEY = 'mm.theme-mode';

function isMode(value: string | null): value is ThemeMode {
  return value === 'system' || value === 'dark' || value === 'light';
}

class ThemeStore {
  mode = $state<ThemeMode>('system');
  systemDark = $state(true);

  get resolved(): ResolvedTheme {
    if (this.mode === 'system') return this.systemDark ? 'dark' : 'light';
    return this.mode;
  }

  setMode(mode: ThemeMode): void {
    this.mode = mode;
    this.apply();
    try {
      localStorage.setItem(STORAGE_KEY, mode);
    } catch {
      // Настройка не сохранилась — тема всё равно применяется до перезапуска.
    }
  }

  apply(): void {
    document.documentElement.dataset.theme = this.resolved;
  }

  /** Читает сохранённый режим и следит за системной темой. */
  init(): () => void {
    try {
      const saved = localStorage.getItem(STORAGE_KEY);
      if (isMode(saved)) this.mode = saved;
    } catch {
      // localStorage недоступен — остаётся «Системная».
    }

    const query = window.matchMedia('(prefers-color-scheme: dark)');
    this.systemDark = query.matches;

    const onSystemChange = (event: MediaQueryListEvent) => {
      this.systemDark = event.matches;
      if (this.mode === 'system') this.apply();
    };

    query.addEventListener('change', onSystemChange);
    this.apply();

    return () => query.removeEventListener('change', onSystemChange);
  }
}

export const theme = new ThemeStore();
