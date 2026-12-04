export type AdminSection = 'users' | 'sessions' | 'files' | 'stats' | 'audit';

const ADMIN_PREFIX = '/admin';
const INVITE_PREFIX = '/invite/';
const SECTIONS: AdminSection[] = ['users', 'sessions', 'files', 'stats', 'audit'];

function currentPath(): string {
  if (typeof window === 'undefined') return '/';
  return window.location.pathname || '/';
}

function isSection(value: string): value is AdminSection {
  return (SECTIONS as string[]).includes(value);
}

class RouteStore {
  path = $state(currentPath());

  /** `/admin` и всё, что под ним. */
  get isAdmin(): boolean {
    return this.path === ADMIN_PREFIX || this.path.startsWith(`${ADMIN_PREFIX}/`);
  }

  /** Код из `/invite/<code>`; `null` — это не маршрут приглашения. */
  get inviteCode(): string | null {
    if (!this.path.startsWith(INVITE_PREFIX)) return null;
    const code = this.path.slice(INVITE_PREFIX.length).replace(/^\/+|\/+$/g, '');
    return code.length > 0 ? code : null;
  }

  /** Раздел панели из пути; неизвестный хвост — «Пользователи». */
  get adminSection(): AdminSection {
    const rest = this.path.slice(ADMIN_PREFIX.length).replace(/^\/+|\/+$/g, '');
    return isSection(rest) ? rest : 'users';
  }

  navigate(path: string): void {
    if (path === this.path) return;
    window.history.pushState({}, '', path);
    this.path = path;
  }

  /** Подписка на кнопку «Назад»/«Вперёд». Возвращает очистку. */
  init(): () => void {
    const onPop = () => {
      this.path = currentPath();
    };

    window.addEventListener('popstate', onPop);
    return () => window.removeEventListener('popstate', onPop);
  }
}

export const route = new RouteStore();
