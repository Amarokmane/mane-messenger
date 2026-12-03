<script lang="ts">
  import MessageStatus from './MessageStatus.svelte';
  import AttachmentView from './AttachmentView.svelte';
  import AttachmentAlbum from './AttachmentAlbum.svelte';
  import { albumOf } from './attachments';
  import { formatTime } from '../time';
  import type { Message } from '../types';

  let {
    message,
    onmenu,
  }: {
    message: Message;
    onmenu?: (event: MouseEvent, message: Message) => void;
  } = $props();

  function openMenu(event: MouseEvent): void {
    if (!onmenu) return;
    onmenu(event, message);
  }

  const attachments = $derived(albumOf(message));
</script>

<div class="row" class:own={message.own} role="article" oncontextmenu={openMenu}>
  <div
    class="bubble"
    class:own={message.own}
    class:failed={message.status === 'failed'}
    class:deleted={message.deleted}
  >
    {#if message.deleted}
      <p class="text deleted-text">Сообщение удалено</p>
    {:else}
      {#if attachments.length === 1}
        <div class="attachment">
          <AttachmentView attachment={attachments[0]} />
        </div>
      {:else if attachments.length > 1}
        <div class="attachment">
          <AttachmentAlbum {attachments} />
        </div>
      {/if}
      {#if message.text}
        <p class="text">{message.text}</p>
      {/if}
    {/if}
    <div class="meta">
      <span class="time num">{formatTime(message.sentAt)}</span>
      {#if message.own && message.status && !message.deleted}
        <MessageStatus status={message.status} reason={message.failReason ?? null} />
      {/if}
    </div>
  </div>

  {#if onmenu}
    <button
      type="button"
      class="more"
      title="Действия с сообщением"
      aria-label="Действия с сообщением"
      aria-haspopup="menu"
      onclick={openMenu}
    >
      <span aria-hidden="true">⋯</span>
    </button>
  {/if}
</div>

<style>
  .row {
    position: relative;
    display: flex;
    flex: none;
    justify-content: flex-start;
    width: 100%;
  }

  .row.own {
    justify-content: flex-end;
  }

  .bubble {
    display: flex;
    flex-direction: column;
    max-width: max(240px, 68%);
    padding: 10px 14px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    border-bottom-left-radius: 4px;
    background: var(--surface);
    color: var(--text);
  }

  .bubble.own {
    border-color: color-mix(in srgb, var(--accent) 20%, transparent);
    border-bottom-right-radius: 4px;
    border-bottom-left-radius: var(--radius);
    background: color-mix(in srgb, var(--accent) 12%, transparent);
  }

  .bubble.failed {
    border-color: color-mix(in srgb, var(--danger) 45%, transparent);
  }

  .bubble.deleted {
    background: var(--surface-2);
  }

  .text {
    margin: 0;
    overflow-wrap: anywhere;
    font-size: 14px;
    line-height: 1.45;
    white-space: pre-wrap;
  }

  .attachment {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .attachment + .text {
    margin-top: 4px;
  }

  .deleted-text {
    color: var(--muted);
    font-style: italic;
  }

  .meta {
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: 6px;
    margin-top: 4px;
    color: var(--muted);
    font-size: 12px;
    font-weight: 500;
    line-height: 1;
  }

  .time {
    flex: none;
  }

  .more {
    display: inline-flex;
    flex: none;
    align-items: center;
    justify-content: center;
    align-self: center;
    width: 24px;
    height: 24px;
    margin: 0 4px;
    border: 1px solid transparent;
    border-radius: 8px;
    background: none;
    color: var(--muted);
    font-size: 16px;
    line-height: 1;
    opacity: 0;
    transition:
      opacity var(--t) var(--ease),
      background-color var(--t) var(--ease),
      color var(--t) var(--ease);
  }

  .row:hover .more,
  .more:focus-visible {
    opacity: 1;
  }

  .more:hover {
    background: var(--surface-2);
    color: var(--text);
  }

  .row.own .more {
    order: -1;
  }
</style>
