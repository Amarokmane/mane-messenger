<script lang="ts">
  import { tick } from 'svelte';
  import { chats } from '../chats.svelte';

  let cancelButton = $state<HTMLButtonElement | null>(null);
  let dialog = $state<HTMLDivElement | null>(null);

  const conversation = $derived(chats.pendingDelete);

  function onKeydown(event: KeyboardEvent): void {
    if (event.key === 'Escape') chats.cancelDelete();
  }

  $effect(() => {
    const node = dialog;
    if (!node) return;
    const root: HTMLElement = node;

    const previous =
      document.activeElement instanceof HTMLElement ? document.activeElement : null;

    function onTrapKeydown(event: KeyboardEvent): void {
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        chats.cancelDelete();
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

    root.addEventListener('keydown', onTrapKeydown);

    return () => {
      root.removeEventListener('keydown', onTrapKeydown);
      if (previous?.isConnected) previous.focus();
      else document.querySelector<HTMLElement>('.composer textarea')?.focus();
    };
  });

  $effect(() => {
    if (conversation) {
      void tick().then(() => cancelButton?.focus());
    }
  });
</script>

<svelte:window onkeydown={onKeydown} />

{#if conversation}
  <div class="overlay">
    <div
      bind:this={dialog}
      class="dialog"
      role="dialog"
      aria-modal="true"
      aria-labelledby="delete-title"
    >
      <h2 id="delete-title">Удалить переписку?</h2>
      <p class="dialog-text">
        Переписка исчезнет у вас на всех устройствах. У собеседника и в админке сообщения
        останутся.
      </p>
      {#if chats.deleteError}
        <p class="dialog-error" role="alert">{chats.deleteError}</p>
      {/if}
      <div class="dialog-actions">
        <button
          type="button"
          class="dialog-btn"
          bind:this={cancelButton}
          onclick={() => chats.cancelDelete()}
        >
          Отмена
        </button>
        <button
          type="button"
          class="dialog-btn danger-solid"
          disabled={chats.deleting}
          onclick={() => void chats.confirmDelete()}
        >
          Удалить
        </button>
      </div>
    </div>
  </div>
{/if}

<style>
  .overlay {
    position: fixed;
    inset: 0;
    z-index: 200;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 16px;
    background: color-mix(in srgb, var(--bg) 72%, transparent);
  }

  .dialog {
    width: 360px;
    max-width: 100%;
    padding: 20px;
    border: 1px solid var(--border);
    border-radius: var(--radius-card);
    background: var(--surface);
  }

  .dialog h2 {
    margin: 0;
    font-size: 16px;
    font-weight: 600;
    letter-spacing: -0.01em;
    line-height: 1.3;
  }

  .dialog-text {
    margin: 6px 0 0;
    color: var(--muted);
    font-size: 13px;
    line-height: 1.4;
  }

  .dialog-error {
    margin: 10px 0 0;
    color: var(--danger);
    font-size: 13px;
    line-height: 1.4;
  }

  .dialog-actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    margin-top: 20px;
  }

  .dialog-btn {
    height: 32px;
    padding: 0 12px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface-2);
    color: var(--text);
    font-size: 14px;
    font-weight: 500;
    transition: border-color var(--t) var(--ease);
  }

  .dialog-btn:hover {
    border-color: var(--muted);
  }

  .dialog-btn.danger-solid {
    border-color: var(--danger);
    background: var(--danger);
    color: var(--bg);
  }

  .dialog-btn.danger-solid:hover {
    border-color: var(--danger);
  }

  .dialog-btn:disabled {
    opacity: 0.6;
    cursor: default;
  }

  @media (max-width: 720px) {
    .overlay {
      padding: 16px;
    }

    .dialog {
      width: 100%;
      max-width: none;
    }

    .dialog-actions {
      flex-wrap: wrap;
    }

    .dialog-btn {
      flex: 1 1 120px;
      min-height: 44px;
    }
  }
</style>
