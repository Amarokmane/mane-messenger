import type { Tab } from './types';

const SIDEBAR_KEY = 'mane.sidebar.collapsed';

function readSidebarCollapsed(): boolean {
  if (typeof window === 'undefined') return false;
  try {
    return window.localStorage.getItem(SIDEBAR_KEY) === '1';
  } catch {
    return false;
  }
}

class LayoutStore {
  tab = $state<Tab>('chats');
  width = $state(1100);
  compact = $state(false);
  /** ≤720px: нижняя навигация вместо рейки, одноколоночные экраны. */
  isMobile = $state(
    typeof window !== 'undefined' && window.matchMedia('(max-width: 720px)').matches,
  );
  devMenuOpen = $state(false);
  /** Desktop: боковая панель свёрнута до полосы иконок. */
  sidebarCollapsed = $state(readSidebarCollapsed());

  /** 900–999px: список уже 240px. */
  get narrow(): boolean {
    return this.width < 1000;
  }

  setTab(tab: Tab): void {
    this.tab = tab;
  }

  setSidebarCollapsed(collapsed: boolean): void {
    this.sidebarCollapsed = collapsed;
    try {
      window.localStorage.setItem(SIDEBAR_KEY, collapsed ? '1' : '0');
    } catch {
      // Приватный режим или квота — состояние живёт только в сессии.
    }
  }

  toggleSidebar(): void {
    this.setSidebarCollapsed(!this.sidebarCollapsed);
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
