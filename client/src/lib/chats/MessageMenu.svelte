<script lang="ts">
  import type { Message } from '../types';
  import { copyTextOf } from './message-meta';

  let {
    x,
    y,
    messages,
    onreply,
    oncopy,
    onforward,
    ondelete,
    onselect,
  }: {
    x: number;
    y: number;
    messages: Message[];
    onreply?: (message: Message) => void;
    oncopy?: () => void;
    onforward?: (ids: string[]) => void;
    ondelete?: (messages: Message[], scope: 'me' | 'all') => void;
    onselect?: (messages: Message[]) => void;
  } = $props();

  let menu = $state<HTMLDivElement | null>(null);
  let top = $state(0);
  let left = $state(0);

  const single = $derived(messages.length === 1 ? messages[0] : null);
  const copyBody = $derived(copyTextOf(messages));
  const canCopy = $derived(copyBody.length > 0);
  const canReply = $derived(single !== null && !single.deleted);
  const canForward = $derived(messages.length > 0 && messages.length <= 20);
  const canDeleteAll = $derived(
    messages.length > 0 && messages.every((message) => message.own && !message.deleted),
  );

  /** Прижимаем карточку к границам окна после измерения. */
  $effect(() => {
    const node = menu;
    x;
    y;

    if (!node) return;

    const rect = node.getBoundingClientRect();
    const gap = 8;
    left = Math.max(gap, Math.min(x, window.innerWidth - rect.width - gap));
    top = Math.max(gap, Math.min(y, window.innerHeight - rect.height - gap));
  });

  function reply(): void {
    if (!single || !canReply) return;
    onreply?.(single);
  }

  function copy(): void {
    if (!canCopy) return;
    oncopy?.();
  }

  function forward(): void {
    if (!canForward) return;
    onforward?.(messages.map((message) => message.id));
  }

  function remove(scope: 'me' | 'all'): void {
    if (scope === 'all' && !canDeleteAll) return;
    ondelete?.(messages, scope);
  }

  function select(): void {
    onselect?.(messages);
  }
</script>

<div
  bind:this={menu}
  class="menu"
  data-message-menu
  role="menu"
  aria-label="Действия с сообщением"
  style:top="{top}px"
  style:left="{left}px"
>
  {#if single}
    <button
      type="button"
      role="menuitem"
      class="item"
      disabled={!canReply}
      onclick={reply}
    >
      Ответить
    </button>
  {/if}
  <button type="button" role="menuitem" class="item" disabled={!canCopy} onclick={copy}>
    Копировать
  </button>
  <button
    type="button"
    role="menuitem"
    class="item"
    disabled={!canForward}
    onclick={forward}
  >
    Переслать
  </button>
  <button type="button" role="menuitem" class="item" onclick={() => remove('me')}>
    Удалить у себя
  </button>
  {#if canDeleteAll}
    <button
      type="button"
      role="menuitem"
      class="item danger"
      onclick={() => remove('all')}
    >
      Удалить у всех
    </button>
  {/if}
  <button type="button" role="menuitem" class="item" onclick={select}>Выделить</button>
</div>

<style>
  .menu {
    position: fixed;
    z-index: 150;
    display: flex;
    flex-direction: column;
    width: 190px;
    padding: 5px;
    border: 1px solid var(--border);
    border-radius: var(--radius-card);
    background: var(--surface);
    box-shadow: var(--shadow-menu);
  }

  .item {
    height: 36px;
    padding: 0 10px;
    border-radius: 9px;
    color: var(--text);
    font-size: 13px;
    font-weight: 500;
    text-align: left;
    transition: background-color var(--t) var(--ease);
  }

  @media (hover: hover) {
    .item:hover:not(:disabled) {
      background: color-mix(in srgb, var(--text) 6%, var(--surface));
    }
  }

  .item:disabled {
    color: var(--muted);
    opacity: 0.55;
  }

  .item.danger {
    color: var(--danger);
  }

  @media (max-width: 720px) {
    .item {
      min-height: 44px;
    }
  }
</style>
