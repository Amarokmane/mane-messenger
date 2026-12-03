<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import AdminApp from './lib/admin/AdminApp.svelte';
  import AddContact from './lib/contacts/AddContact.svelte';
  import BottomNav from './lib/BottomNav.svelte';
  import ConnectionBanner from './lib/ConnectionBanner.svelte';
  import DevMenu from './lib/DevMenu.svelte';
  import RailNav from './lib/RailNav.svelte';
  import { appearance } from './lib/appearance.svelte';
  import BackgroundLayer from './lib/appearance/BackgroundLayer.svelte';
  import { auth } from './lib/auth.svelte';
  import Login from './lib/auth/Login.svelte';
  import Register from './lib/auth/Register.svelte';
  import ResetPassword from './lib/auth/ResetPassword.svelte';
  import ChatsView from './lib/chats/ChatsView.svelte';
  import { chats } from './lib/chats.svelte';
  import { initFocusRefresh } from './lib/lifecycle';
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

  // Тихая проверка обновлений — один раз после входа, не чаще раза в сутки.
  $effect(() => {
    if (auth.state === 'authenticated' && !autoCheckStarted) {
      autoCheckStarted = true;
      void updates.autoCheckIfDue();
    }
  });

  onMount(() => {
    const stopViewport = initViewport();
    const stopRoute = route.init();
    const stopFocusRefresh = initFocusRefresh();
    focusState.init();
    notifications.init();
    void auth.restore();

    return () => {
      stopViewport();
      stopRoute();
      stopFocusRefresh();
    };
  });

  onDestroy(() => void chats.stop());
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
    <div class="app">
      {#if !layout.isMobile}
        <RailNav />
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
