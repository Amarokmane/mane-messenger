<script lang="ts">
  import Icon from './Icon.svelte';
  import { layout } from './layout.svelte';
  import type { IconName, Tab } from './types';

  const items: { id: Tab; label: string; icon: IconName }[] = [
    { id: 'chats', label: 'Чаты', icon: 'chats' },
    { id: 'settings', label: 'Настройки', icon: 'settings' },
    { id: 'profile', label: 'Профиль', icon: 'user' },
  ];
</script>

<nav class="bottom-nav" aria-label="Навигация">
  {#each items as item (item.id)}
    <button
      type="button"
      class="tab"
      class:active={layout.tab === item.id}
      aria-current={layout.tab === item.id ? 'page' : undefined}
      onclick={() => layout.setTab(item.id)}
    >
      <Icon name={item.icon} size={22} />
      <span class="label">{item.label}</span>
    </button>
  {/each}
</nav>

<style>
  .bottom-nav {
    display: flex;
    flex: none;
    align-items: stretch;
    height: calc(56px + env(safe-area-inset-bottom));
    padding-bottom: env(safe-area-inset-bottom);
    border-top: 1px solid var(--border);
    background: var(--surface);
    z-index: 40;
  }

  .tab {
    display: flex;
    flex: 1;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 2px;
    min-width: 0;
    min-height: 44px;
    color: var(--muted);
    transition: color var(--t) var(--ease);
  }

  .tab.active {
    color: var(--accent);
  }

  .label {
    max-width: 100%;
    overflow: hidden;
    font-size: 11px;
    font-weight: 500;
    line-height: 1.2;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
</style>
