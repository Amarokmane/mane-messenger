<script lang="ts">
  import { updates } from './updates.svelte';

  /** Скрываем баннер до следующей проверки, чтобы не мешал. */
  let dismissed = $state<string | null>(null);

  const version = $derived(updates.availableVersion ?? '');
  const visible = $derived(
    (updates.state === 'available' ||
      updates.state === 'downloading' ||
      updates.state === 'ready') &&
      dismissed !== version,
  );

  const text = $derived.by(() => {
    if (updates.state === 'downloading') {
      return `Загрузка обновления${updates.progress > 0 ? ` — ${updates.progress}%` : '…'}`;
    }
    if (updates.state === 'ready') return 'Обновление готово';
    return `Доступна версия ${version}`;
  });

  function act(): void {
    if (updates.state === 'ready') {
      if (updates.android) void updates.install();
      else void updates.relaunch();
    } else if (updates.state === 'available') void updates.install();
  }
</script>

{#if visible}
  <div class="banner" role="status" aria-live="polite">
    <span class="dot" aria-hidden="true"></span>
    <span class="text">{text}</span>
    <button
      type="button"
      class="action"
      disabled={updates.state === 'downloading'}
      onclick={act}
    >
      {updates.state === 'ready'
        ? updates.android
          ? 'Установить'
          : 'Перезапустить'
        : 'Обновить'}
    </button>
    {#if updates.state === 'available'}
      <button
        type="button"
        class="close"
        title="Скрыть"
        aria-label="Скрыть уведомление об обновлении"
        onclick={() => (dismissed = version)}
      >
        ×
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
    min-height: 32px;
    padding: 0 12px;
    border-bottom: 1px solid var(--border);
    background: color-mix(in srgb, var(--accent) 12%, var(--surface-2));
    color: var(--text);
    font-size: 12px;
    font-weight: 500;
  }

  .dot {
    width: 6px;
    height: 6px;
    border-radius: 999px;
    background: var(--accent);
  }

  .text {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .action {
    flex: none;
    height: 22px;
    margin-left: auto;
    padding: 0 10px;
    border: 1px solid color-mix(in srgb, var(--accent) 55%, transparent);
    border-radius: 6px;
    background: color-mix(in srgb, var(--accent) 18%, transparent);
    color: var(--text);
    font-size: 11px;
    font-weight: 600;
  }

  .action:hover:not(:disabled) {
    background: color-mix(in srgb, var(--accent) 28%, transparent);
  }

  .action:disabled {
    opacity: 0.6;
  }

  .close {
    flex: none;
    width: 22px;
    height: 22px;
    border-radius: 6px;
    color: var(--muted);
    font-size: 16px;
    line-height: 1;
  }

  .close:hover {
    background: var(--surface);
    color: var(--text);
  }
</style>
