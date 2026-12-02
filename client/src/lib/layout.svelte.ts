import type { Tab } from './types';

class LayoutStore {
  tab = $state<Tab>('chats');
  width = $state(1100);
  compact = $state(false);
  /** ≤720px: нижняя навигация вместо рейки, одноколоночные экраны. */
  isMobile = $state(
    typeof window !== 'undefined' && window.matchMedia('(max-width: 720px)').matches,
  );
  devMenuOpen = $state(false);

  /** 900–999px: список уже 240px. */
  get narrow(): boolean {
    return this.width < 1000;
  }

  setTab(tab: Tab): void {
    this.tab = tab;
  }

  openDevMenu(): void {
    this.devMenuOpen = true;
  }

  closeDevMenu(): void {
    this.devMenuOpen = false;
  }

  toggleDevMenu(): void {
    this.devMenuOpen = !this.devMenuOpen;
  }
}

export const layout = new LayoutStore();

/**
 * Подписка на ширину окна. Вызывается из App при монтировании,
 * возвращает функцию очистки.
 */
export function initViewport(): () => void {
  const mobileQuery = window.matchMedia('(max-width: 720px)');

  const read = () => {
    layout.width = window.innerWidth;
    layout.compact = window.innerWidth < 900;
    layout.isMobile = mobileQuery.matches;
  };

  const compactQuery = window.matchMedia('(max-width: 899px)');
  const onCompactChange = (event: MediaQueryListEvent) => {
    layout.compact = event.matches;
    layout.width = window.innerWidth;
  };

  const onMobileChange = (event: MediaQueryListEvent) => {
    layout.isMobile = event.matches;
    layout.width = window.innerWidth;
  };

  read();
  window.addEventListener('resize', read);
  compactQuery.addEventListener('change', onCompactChange);
  mobileQuery.addEventListener('change', onMobileChange);

  return () => {
    window.removeEventListener('resize', read);
    compactQuery.removeEventListener('change', onCompactChange);
    mobileQuery.removeEventListener('change', onMobileChange);
  };
}
