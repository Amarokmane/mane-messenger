<script lang="ts">
  import Icon from './Icon.svelte';
  import { layout } from './layout.svelte';
  import type { IconName, Tab } from './types';

  let { vertical = false }: { vertical?: boolean } = $props();

  const items: { id: Tab; label: string; icon: IconName }[] = [
    { id: 'chats', label: 'Чаты', icon: 'chats' },
    { id: 'settings', label: 'Настройки', icon: 'settings' },
    { id: 'profile', label: 'Профиль', icon: 'user' },
  ];
</script>

<nav class="rail" class:vertical aria-label="Навигация">
  {#each items as item (item.id)}
    <button
      type="button"
      class="rail-item"
      class:active={layout.tab === item.id}
      aria-current={layout.tab === item.id ? 'page' : undefined}
      aria-label={item.label}
      title={item.label}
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
    gap: 2px;
    align-items: stretch;
    width: 100%;
    padding: 6px 8px;
    background: transparent;
  }

  .rail.vertical {
    flex-direction: column;
    gap: 4px;
    padding: 6px;
  }

  .rail-item {
    position: relative;
    display: flex;
    flex: 1;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 4px;
    min-width: 0;
    height: 44px;
    padding: 6px 0;
    border-radius: var(--radius);
    color: var(--muted);
    transition:
      background-color var(--t) var(--ease),
      color var(--t) var(--ease);
  }

  .rail.vertical .rail-item {
    height: 56px;
  }

  .rail-item:hover {
    background: var(--surface-2);
    color: var(--text);
  }

  .rail-item.active {
    background: var(--surface-2);
    color: var(--text);
  }

  .bar {
    position: absolute;
    bottom: 3px;
    left: 50%;
    width: 18px;
    height: 2px;
    border-radius: 2px;
    background: transparent;
    transform: translateX(-50%);
    transition: background-color var(--t) var(--ease);
  }

  .rail-item.active .bar {
    background: var(--accent);
  }

  .rail.vertical .bar {
    top: 8px;
    bottom: 8px;
    left: 0;
    width: 2px;
    height: auto;
    border-radius: 0;
    transform: none;
  }

  .label {
    max-width: 100%;
    overflow: hidden;
    font-size: 11px;
    font-weight: 500;
    line-height: 1;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
</style>
