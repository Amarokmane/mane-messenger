<script lang="ts">
  import { onMount, tick } from 'svelte';
  import type { Message } from '../types';
  import { copyTextOf } from './message-meta';

  let {
    x,
    y,
    messages,
    onreply,
    oncopy,
    onforward,
    onsave,
    ondelete,
    onselect,
    onretry,
    ondiscard,
    onedit,
    onpin,
    canPin = false,
    pinnedId = null,
    onclose,
  }: {
    x: number;
    y: number;
    messages: Message[];
    onreply?: (message: Message) => void;
    oncopy?: () => void;
    onforward?: (ids: string[]) => void;
    onsave?: (ids: string[]) => void;
    ondelete?: (messages: Message[], scope: 'me' | 'all') => void;
    onselect?: (messages: Message[]) => void;
    onretry?: (message: Message) => void;
    ondiscard?: (message: Message) => void;
    /** M20: «Изменить» для своего текстового сообщения. */
    onedit?: (message: Message) => void;
    /** M20: «Закрепить»/«Открепить» с учётом прав. */
    onpin?: (message: Message) => void;
    /** M20: текущий пользователь может закреплять в этой беседе. */
    canPin?: boolean;
    /** M20: id уже закреплённого сообщения этой беседы. */
    pinnedId?: string | null;
    onclose?: () => void;
  } = $props();

  let menu = $state<HTMLDivElement | null>(null);
  let top = $state(0);
  let left = $state(0);

  onMount(() => {
    const onBack = (event: Event): void => {
      event.preventDefault();
      onclose?.();
    };
    window.addEventListener('mm-back', onBack);
    return () => window.removeEventListener('mm-back', onBack);
  });

  const single = $derived(messages.length === 1 ? messages[0] : null);
  const failed = $derived(single !== null && single.status === 'failed');
  const copyBody = $derived(copyTextOf(messages));
  const canCopy = $derived(copyBody.length > 0);
  const canReply = $derived(
    single !== null && !single.deleted && single.status !== 'failed',
  );
  const canForward = $derived(
    messages.length > 0 &&
      messages.length <= 20 &&
      messages.every(
        (message) =>
          message.status !== 'failed' &&
          message.kind !== 'system' &&
          message.canForward !== false,
      ),
  );
  const canDeleteAll = $derived(
    messages.length > 0 &&
      messages.every(
        (message) =>
          message.own &&
          !message.deleted &&
          message.status !== 'failed' &&
          message.kind !== 'system',
      ),
  );

  const canEdit = $derived(
    single !== null &&
      single.own &&
      !single.deleted &&
      single.status !== 'failed' &&
      single.kind !== 'system' &&
      (single.kind === undefined || single.kind === 'text') &&
      !single.id.startsWith('pending-'),
  );

  const canPinSingle = $derived(
    single !== null &&
      canPin &&
      !single.deleted &&
      single.status !== 'failed' &&
      single.kind !== 'system' &&
      !single.id.startsWith('pending-'),
  );

  const pinnedHere = $derived(single !== null && pinnedId === single.id);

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

  /** Escape закрывает, Tab ходит по пунктам, фокус возвращается на «⋯». */
  $effect(() => {
    const node = menu;
    if (!node) return;
    const root: HTMLElement = node;

    const previous =
      document.activeElement instanceof HTMLElement ? document.activeElement : null;

    function onKeydown(event: KeyboardEvent): void {
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        onclose?.();
        return;
      }

      if (event.key !== 'Tab') return;
      const items = Array.from(
        root.querySelectorAll<HTMLElement>('button:not([disabled])'),
      );
      if (items.length === 0) {
        event.preventDefault();
        return;
      }

      const first = items[0];
      const last = items[items.length - 1];
      const active = document.activeElement;

      if (event.shiftKey && (active === first || !root.contains(active))) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && (active === last || !root.contains(active))) {
        event.preventDefault();
        first.focus();
      }
    }

    root.addEventListener('keydown', onKeydown);
    void tick().then(() => {
      root.querySelector<HTMLElement>('button:not([disabled])')?.focus();
    });

    return () => {
      root.removeEventListener('keydown', onKeydown);
      if (previous?.isConnected) previous.focus();
    };
  });

  function reply(): void {
    if (!single || !canReply) return;
    onreply?.(single);
  }

  function retry(): void {
    if (!single || single.status !== 'failed') return;
    onretry?.(single);
  }

  function discard(): void {
    if (!single || single.status !== 'failed') return;
    ondiscard?.(single);
  }

  function copy(): void {
    if (!canCopy) return;
    oncopy?.();
  }

  function forward(): void {
    if (!canForward) return;
    onforward?.(messages.map((message) => message.id));
  }

  /** M18: пересылка в «Избранное» без диалога выбора получателя. */
  function save(): void {
    if (!canForward) return;
    onsave?.(messages.map((message) => message.id));
  }

  function remove(scope: 'me' | 'all'): void {
    if (scope === 'all' && !canDeleteAll) return;
    ondelete?.(messages, scope);
  }

  function select(): void {
    onselect?.(messages);
  }

  function edit(): void {
    if (!single || !canEdit) return;
    onedit?.(single);
  }

  function pin(): void {
    if (!single || !canPinSingle) return;
    onpin?.(single);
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
  {#if failed}
    <button type="button" role="menuitem" class="item" onclick={retry}>
      Повторить отправку
    </button>
    <button
      type="button"
      role="menuitem"
      class="item danger"
      onclick={discard}
    >
      Удалить
    </button>
  {:else}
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
    {#if canEdit}
      <button type="button" role="menuitem" class="item" onclick={edit}>
        Изменить
      </button>
    {/if}
    {#if canPinSingle}
      <button type="button" role="menuitem" class="item" onclick={pin}>
        {pinnedHere ? 'Открепить' : 'Закрепить'}
      </button>
    {/if}
    <button type="button" role="menuitem" class="item" disabled={!canCopy} onclick={copy}>
      Копировать
    </button>
    {#if canForward}
      <button
        type="button"
        role="menuitem"
        class="item"
        disabled={!canForward}
        onclick={forward}
      >
        Переслать
      </button>
      <button
        type="button"
        role="menuitem"
        class="item"
        disabled={!canForward}
        onclick={save}
      >
        В избранное
      </button>
    {/if}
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
  {/if}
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
