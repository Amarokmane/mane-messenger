<script lang="ts">
  import { chats } from './chats.svelte';
  import { connection } from './connection.svelte';

  const text = $derived(
    connection.connecting
      ? 'Синхронизация…'
      : connection.state === 'offline'
        ? 'Нет соединения'
        : 'Переподключение…',
  );
</script>

{#if connection.visible}
  <div
    class="banner"
    class:warning={connection.warning}
    class:offline={connection.state === 'offline'}
    role="status"
    aria-live="polite"
  >
    <span class="dot" aria-hidden="true"></span>
    <span class="text">{text}</span>
    {#if connection.state === 'offline'}
      <span class="note">Отправка продолжится после подключения</span>
      <button type="button" class="retry" onclick={() => void chats.retry()}>
        Повторить
      </button>
    {/if}
  </div>
{/if}

<style>
  .banner {
    display: flex;
    flex: none;
    align-items: center;
    gap: 8px;
    height: 32px;
    padding: 0 12px;
    border-bottom: 1px solid var(--border);
    background: var(--surface-2);
    color: var(--muted);
    font-size: 12px;
    font-weight: 500;
  }

  .banner.warning {
    color: var(--warning);
  }

  .banner.offline {
    color: var(--danger);
  }

  .dot {
    width: 6px;
    height: 6px;
    border-radius: 999px;
    background: currentColor;
  }

  .text {
    flex: none;
  }

  .note {
    overflow: hidden;
    color: var(--muted);
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .retry {
    flex: none;
    height: 22px;
    margin-left: auto;
    padding: 0 8px;
    border: 1px solid var(--border);
    border-radius: 6px;
    color: var(--text);
    font-size: 11px;
    font-weight: 600;
  }

  .retry:hover {
    background: var(--surface);
  }
</style>
