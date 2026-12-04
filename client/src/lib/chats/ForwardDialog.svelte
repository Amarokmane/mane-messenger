<script lang="ts">
  import { tick } from 'svelte';
  import type { Conversation } from '../types';
  import Avatar from '../Avatar.svelte';

  let {
    conversations,
    busy = false,
    error = '',
    onpick,
    onclose,
  }: {
    conversations: Conversation[];
    busy?: boolean;
    error?: string;
    onpick: (conversationId: string) => void;
    onclose: () => void;
  } = $props();

  let dialog = $state<HTMLDivElement | null>(null);

  $effect(() => {
    const node = dialog;
    if (!node) return;
    const root: HTMLElement = node;

    const previous =
      document.activeElement instanceof HTMLElement ? document.activeElement : null;

    function onKeydown(event: KeyboardEvent): void {
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        onclose();
        return;
      }

      if (event.key !== 'Tab') return;
      const items = Array.from(
        root.querySelectorAll<HTMLElement>(
          'button:not([disabled]), [href], input:not([disabled]), [tabindex]:not([tabindex="-1"])',
        ),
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
      node.querySelector<HTMLElement>('button:not([disabled])')?.focus();
    });

    return () => {
      root.removeEventListener('keydown', onKeydown);
      if (previous?.isConnected) previous.focus();
      else document.querySelector<HTMLElement>('.composer textarea')?.focus();
    };
  });
</script>

<div class="overlay">
  <div
    bind:this={dialog}
    class="dialog"
    role="dialog"
    aria-modal="true"
    aria-labelledby="forward-title"
  >
    <h2 id="forward-title">Переслать</h2>

    {#if conversations.length === 0}
      <p class="dialog-text">Нет бесед для пересылки.</p>
    {:else}
      <ul class="list scroll-area">
        {#each conversations as conversation (conversation.id)}
          <li>
            <button
              type="button"
              class="peer"
              disabled={busy}
              onclick={() => onpick(conversation.id)}
            >
              <Avatar initials={conversation.initials} size={32} src={conversation.avatarUrl} />
              <span class="name">{conversation.name}</span>
            </button>
          </li>
        {/each}
      </ul>
    {/if}

    {#if error}
      <p class="dialog-error" role="alert">{error}</p>
    {/if}

    <div class="dialog-actions">
      <button type="button" class="dialog-btn" disabled={busy} onclick={onclose}>
        {busy ? 'Отправка…' : 'Отмена'}
      </button>
    </div>
  </div>
</div>

<style>
  .overlay {
    position: fixed;
    inset: 0;
    z-index: 200;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 16px;
    background: color-mix(in srgb, var(--bg) 66%, transparent);
    -webkit-backdrop-filter: blur(6px);
    backdrop-filter: blur(6px);
  }

  .dialog {
    display: flex;
    flex-direction: column;
    width: 380px;
    max-width: 100%;
    max-height: min(520px, calc(100vh - 48px));
    padding: 20px;
    border: 1px solid var(--border);
    border-radius: var(--radius-panel);
    background: var(--surface);
    box-shadow: var(--shadow-float);
  }

  h2 {
    margin: 0;
    font-size: 16px;
    font-weight: 600;
    letter-spacing: -0.01em;
  }

  .dialog-text {
    margin: 8px 0 0;
    color: var(--muted);
    font-size: 13px;
  }

  .list {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-height: 0;
    margin: 12px 0 0;
    padding: 0;
    overflow-y: auto;
    list-style: none;
  }

  .peer {
    display: flex;
    align-items: center;
    gap: 10px;
    width: 100%;
    height: 46px;
    padding: 0 10px;
    border-radius: 10px;
    color: var(--text);
    text-align: left;
    transition: background-color var(--t) var(--ease);
  }

  @media (hover: hover) {
    .peer:hover:not(:disabled) {
      background: color-mix(in srgb, var(--text) 6%, var(--surface));
    }
  }

  .name {
    overflow: hidden;
    font-size: 14px;
    font-weight: 500;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .dialog-error {
    margin: 8px 0 0;
    color: var(--danger);
    font-size: 12px;
  }

  .dialog-actions {
    display: flex;
    justify-content: flex-end;
    margin-top: 16px;
  }

  .dialog-btn {
    height: 32px;
    padding: 0 14px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface-2);
    color: var(--text);
    font-size: 13px;
    font-weight: 500;
    transition: border-color var(--t) var(--ease);
  }

  .dialog-btn:hover:not(:disabled) {
    border-color: var(--muted);
  }
</style>
