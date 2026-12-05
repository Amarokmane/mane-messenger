import { auth } from './auth.svelte';
import { chats } from './chats.svelte';
import { connection } from './connection.svelte';

/**
 * Обновление по возврату к окну: `visibilitychange` (вкладка стала видимой)
 * и `focus`. Работает и в браузере, и в WebView2 Tauri — там окно тоже
 * присылает эти DOM-события, отдельный Tauri API не нужен.
 *
 * События схлопываются: не чаще одного обновления в секунду.
 */
const MIN_INTERVAL_MS = 1000;

export function initFocusRefresh(): () => void {
  let lastAt = 0;
  let timer: number | null = null;

  function fire(): void {
    timer = null;
    lastAt = Date.now();
    void chats.refresh();
    void auth.refresh();
    // После сна Android сокет мог умереть; поднимаем поток заново.
    if (auth.state === 'authenticated' && connection.state === 'offline') {
      void chats.retry();
    }
  }

  function schedule(): void {
    if (timer !== null) return;

    const wait = Math.max(0, MIN_INTERVAL_MS - (Date.now() - lastAt));
    timer = window.setTimeout(fire, wait);
  }

  function onVisibility(): void {
    if (document.visibilityState === 'visible') schedule();
  }

  function onFocus(): void {
    schedule();
  }

  document.addEventListener('visibilitychange', onVisibility);
  window.addEventListener('focus', onFocus);

  return () => {
    document.removeEventListener('visibilitychange', onVisibility);
    window.removeEventListener('focus', onFocus);
    if (timer !== null) window.clearTimeout(timer);
  };
}
