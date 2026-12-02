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

<nav class="rail" aria-label="Навигация">
  {#each items as item (item.id)}
    <button
      type="button"
      class="rail-item"
      class:active={layout.tab === item.id}
      aria-current={layout.tab === item.id ? 'page' : undefined}
      onclick={() => layout.setTab(item.id)}
    >
      <span class="bar" aria-hidden="true"></span>
      <Icon name={item.icon} size={20} />
      <span class="label">{item.label}</span>
    </button>
  {/each}
</nav>

<style>
  .rail {
    display: flex;
    flex: none;
    flex-direction: column;
    gap: 4px;
    width: var(--rail);
    padding: 8px 0;
    border-right: 1px solid var(--border);
    background: var(--surface);
  }

  .rail-item {
    position: relative;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 4px;
    width: 100%;
    height: 56px;
    padding: 8px 0;
    color: var(--muted);
    transition:
      background-color var(--t) var(--ease),
      color var(--t) var(--ease);
  }

  .rail-item:hover {
    background: var(--surface-2);
  }

  .rail-item.active {
    background: var(--surface-2);
    color: var(--text);
  }

  .bar {
    position: absolute;
    top: 8px;
    bottom: 8px;
    left: 0;
    width: 2px;
    background: transparent;
  }

  .rail-item.active .bar {
    background: var(--accent);
  }

  .label {
    max-width: 60px;
    overflow: hidden;
    font-size: 11px;
    font-weight: 500;
    line-height: 1;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
</style>
