import { hasTauriBridge } from './ipc';
import { route } from './route.svelte';

/**
 * `mane://invite/<code>`, `mane:///invite/<code>`; регистр не важен.
 * Строгую проверку Crockford-кода делает сервер — здесь только форма ссылки.
 */
const INVITE_URL_RE = /^mane:\/{2,3}invite\/([0-9a-z]{1,64})\/?$/i;

/** Код приглашения из deep link; `null` — ссылка не про приглашение. */
export function inviteCodeFromUrl(raw: string): string | null {
  const match = INVITE_URL_RE.exec(raw.trim());
  return match ? match[1].toUpperCase() : null;
}

function openInvite(raw: string): void {
  const code = inviteCodeFromUrl(raw);
  if (code) route.navigate(`/invite/${code}`);
}

/**
 * Подписка на `mane://invite/<code>`.
 *
 * - холодный старт: `getCurrent()` отдаёт URL, с которым запустили процесс;
 * - уже запущенное приложение: `onOpenUrl()` слушает событие нового URL
 *   (его присылает single-instance после передачи аргументов вторым экземпляром).
 *
 * В браузере ничего не делает. Ошибки плагина глушатся: deep link не должен
 * ронять приложение. Возвращает отписку.
 */
export async function initDeepLinks(): Promise<() => void> {
  if (!hasTauriBridge()) return () => {};

  try {
    const { getCurrent, onOpenUrl } = await import('@tauri-apps/plugin-deep-link');

    try {
      const current = await getCurrent();
      for (const url of current ?? []) openInvite(url);
    } catch {
      // Плагин не смог прочитать стартовые аргументы — не критично.
    }

    const unlisten = await onOpenUrl((urls) => {
      for (const url of urls) openInvite(url);
    });

    return () => unlisten();
  } catch {
    return () => {};
  }
}
