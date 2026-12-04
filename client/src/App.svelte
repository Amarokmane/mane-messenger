<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import AdminApp from './lib/admin/AdminApp.svelte';
  import AddContact from './lib/contacts/AddContact.svelte';
  import BottomNav from './lib/BottomNav.svelte';
  import ConnectionBanner from './lib/ConnectionBanner.svelte';
  import UpdateBanner from './lib/UpdateBanner.svelte';
  import DevMenu from './lib/DevMenu.svelte';
  import Sidebar from './lib/Sidebar.svelte';
  import { appearance } from './lib/appearance.svelte';
  import BackgroundLayer from './lib/appearance/BackgroundLayer.svelte';
  import { auth } from './lib/auth.svelte';
  import Login from './lib/auth/Login.svelte';
  import Register from './lib/auth/Register.svelte';
  import ResetPassword from './lib/auth/ResetPassword.svelte';
  import ChatsView from './lib/chats/ChatsView.svelte';
  import { chats } from './lib/chats.svelte';
  import InviteView from './lib/invite/InviteView.svelte';
  import { initFocusRefresh } from './lib/lifecycle';
  import { initDeepLinks } from './lib/deeplink';
  import { initViewport, layout } from './lib/layout.svelte';
  import { notifications } from './lib/notifications.svelte';
  import { focusState } from './lib/focus.svelte';
  import ProfileView from './lib/profile/ProfileView.svelte';
  import { route } from './lib/route.svelte';
  import SettingsView from './lib/settings/SettingsView.svelte';
  import { updates } from './lib/updates.svelte';

  function onKeydown(event: KeyboardEvent): void {
    if (
      auth.state === 'authenticated' &&
      event.ctrlKey &&
      event.shiftKey &&
      event.key.toLowerCase() === 'd'
    ) {
      event.preventDefault();
      layout.toggleDevMenu();
    }
  }

  let autoCheckStarted = false;
  let stopUpdateTimer: (() => void) | null = null;

  /** Беседа из `/?chat=` или из postMessage service worker'а. */
  let pendingChat = $state<string | null>(null);
  let deepLinkDone = false;

  function chatFromUrl(): string | null {
    if (typeof window === 'undefined') return null;
    const id = new URLSearchParams(window.location.search).get('chat');
    return id && id.length > 0 ? id : null;
  }

  function clearChatParam(): void {
    const url = new URL(window.location.href);
    if (!url.searchParams.has('chat')) return;
    url.searchParams.delete('chat');
    window.history.replaceState({}, '', `${url.pathname}${url.search}${url.hash}`);
  }

  /** Неизвестный id или устаревшая ссылка просто игнорируются. */
  async function openChat(id: string): Promise<void> {
    try {
      if (!chats.conversations.some((conversation) => conversation.id === id)) {
        await chats.loadConversations({ silent: true });
      }
      if (chats.conversations.some((conversation) => conversation.id === id)) {
        chats.select(id);
      }
    } catch {
      // Беседа могла быть удалена — переходить некуда.
    }
  }

  // Токены внешнего вида ставим до первого кадра интерфейса.
  appearance.init();

  $effect(() => {
    const authed = auth.state === 'authenticated';
    appearance.setSyncEnabled(authed);
    if (authed) void appearance.pull();
  });

  $effect(() => {
    const adminRoute = route.isAdmin;
    if (auth.state === 'authenticated' && !adminRoute) void chats.start();
    else if (auth.state === 'guest' || adminRoute) void chats.stop();
  });

  // Проверка обновлений при каждом запуске — сразу, не дожидаясь входа.
  // Если версия новее, она скачивается, ставится и приложение перезапускается.
  $effect(() => {
    if (!autoCheckStarted) {
      autoCheckStarted = true;
      void updates.autoUpdateOnStart();
      stopUpdateTimer = updates.startPeriodicCheck();
    }
  });

  // Переход из уведомления: ждём вход и загруженный список бесед.
  $effect(() => {
    if (deepLinkDone) return;
    if (auth.state !== 'authenticated' || route.isAdmin) return;
    if (chats.conversations.length === 0) return;

    deepLinkDone = true;
    const id = pendingChat;
    pendingChat = null;

    if (id) {
      clearChatParam();
      void openChat(id);
    }
  });

  onMount(() => {
    const stopViewport = initViewport();
    const stopRoute = route.init();
    const stopFocusRefresh = initFocusRefresh();
    focusState.init();
    notifications.init();
    pendingChat = chatFromUrl();

    // Системная кнопка «Назад» на Android: сначала закрываем слои, потом
    // возвращаемся к списку чатов, и только на корне уходим в фон.
    (window as Window & { __mmBack?: () => string }).__mmBack = () => {
      const back = new CustomEvent('mm-back', { cancelable: true });
      window.dispatchEvent(back);
      if (back.defaultPrevented) return 'handled';

      if (chats.searchOpen) {
        chats.searchOpen = false;
        return 'handled';
      }
      if (chats.pendingDeleteId) {
        chats.cancelDelete();
        return 'handled';
      }
      if (chats.profileOpen) {
        chats.profileOpen = false;
        return 'handled';
      }
      if (chats.mobileOpen) {
        chats.mobileOpen = false;
        return 'handled';
      }
      if (layout.tab !== 'chats') {
        layout.setTab('chats');
        return 'handled';
      }
      return 'root';
    };

    let disposed = false;
    let stopDeepLinks: (() => void) | null = null;
    void initDeepLinks().then((stop) => {
      if (disposed) stop();
      else stopDeepLinks = stop;
    });

    const onServiceWorkerMessage = (event: MessageEvent): void => {
      const data = event.data as { type?: unknown; conversationId?: unknown } | null;
      if (!data || data.type !== 'mm:open-chat' || typeof data.conversationId !== 'string') return;

      const id = data.conversationId;
      if (!id) return;

      if (auth.state === 'authenticated' && !route.isAdmin) void openChat(id);
      else pendingChat = id;
    };

    const listensToWorker =
      typeof navigator !== 'undefined' && 'serviceWorker' in navigator;
    if (listensToWorker) {
      navigator.serviceWorker.addEventListener('message', onServiceWorkerMessage);
    }

    // Возврат в окно — повод перепроверить обновления (не чаще MIN_CHECK_GAP).
    const onVisibility = (): void => {
      void updates.checkOnResume();
    };
    document.addEventListener('visibilitychange', onVisibility);
    window.addEventListener('focus', onVisibility);

    void auth.restore();

    return () => {
      disposed = true;
      stopDeepLinks?.();
      stopViewport();
      stopRoute();
      stopFocusRefresh();
      document.removeEventListener('visibilitychange', onVisibility);
      window.removeEventListener('focus', onVisibility);
      if (listensToWorker) {
        navigator.serviceWorker.removeEventListener('message', onServiceWorkerMessage);
      }
    };
  });

  onDestroy(() => {
    stopUpdateTimer?.();
    void chats.stop();
  });
</script>

<svelte:head>
  <title>Mane Messenger</title>
</svelte:head>

<svelte:window onkeydown={onKeydown} />

<BackgroundLayer />

{#if route.isAdmin}
  <AdminApp />
{:else if auth.state === 'checking'}
  <div class="auth-screen">
    <div class="auth-column">
      <div class="auth-brand">
        <div class="auth-skeleton-block" style:width="190px" style:height="30px"></div>
        <div class="auth-skeleton-block" style:width="130px" style:height="14px"></div>
      </div>
      <div class="auth-skeleton-block" style:height="40px"></div>
      <div class="auth-skeleton-block" style:height="40px"></div>
      <div class="auth-skeleton-block" style:height="40px"></div>
    </div>
  </div>
{:else if route.inviteCode}
  <InviteView />
{:else if auth.state === 'guest'}
  {#if auth.view === 'login'}
    <Login />
  {:else if auth.view === 'register'}
    <Register />
  {:else}
    <ResetPassword />
  {/if}
{:else}
  <div class="shell">
    <ConnectionBanner />
  <UpdateBanner />
    <div class="app">
      {#if !layout.isMobile}
        <Sidebar />
      {/if}
      <main class="main">
        {#if layout.tab === 'chats'}
          <ChatsView />
        {:else if layout.tab === 'settings'}
          <SettingsView />
        {:else}
          <ProfileView />
        {/if}
      </main>
    </div>
    {#if layout.isMobile}
      <BottomNav />
    {/if}
  </div>

  <AddContact />

  {#if layout.devMenuOpen}
    <DevMenu />
  {/if}
{/if}

<style>
  .shell {
    display: flex;
    flex-direction: column;
    width: 100%;
    height: 100%;
    height: 100dvh;
    overflow: hidden;
    padding-top: env(safe-area-inset-top);
    background: var(--bg);
  }

  .app {
    display: flex;
    flex: 1;
    width: 100%;
    min-height: 0;
    overflow: hidden;
    background: var(--bg);
  }

  .main {
    display: flex;
    flex: 1;
    min-width: 0;
    min-height: 0;
    overflow: hidden;
  }
</style>
