<script lang="ts">
  import type { Attachment } from '../types';
  import AttachmentGlyph from './AttachmentGlyph.svelte';
  import { formatSize, openAttachment, saveAttachment } from './attachments';

  let { attachment }: { attachment: Attachment } = $props();

  let busy = $state<'open' | 'save' | null>(null);
  let error = $state('');

  function reason(cause: unknown): string {
    return cause instanceof Error && cause.message ? cause.message : 'Не удалось открыть файл';
  }

  async function run(action: 'open' | 'save'): Promise<void> {
    if (busy) return;
    busy = action;
    error = '';

    try {
      if (action === 'open') await openAttachment(attachment.sha);
      else await saveAttachment(attachment.sha, attachment.name);
    } catch (cause) {
      error = reason(cause);
    } finally {
      busy = null;
    }
  }
</script>

<div class="card">
  <div class="head">
    <span class="tile" aria-hidden="true">
      <AttachmentGlyph name="file" size={20} />
    </span>
    <span class="body">
      <span class="name" title={attachment.name}>{attachment.name}</span>
      <span class="meta num">{formatSize(attachment.size)}</span>
    </span>
  </div>

  <div class="actions">
    <button
      type="button"
      class="action"
      disabled={busy !== null}
      title="Открыть файл"
      onclick={() => run('open')}
    >
      <AttachmentGlyph name="open" size={16} />
      <span>Открыть</span>
    </button>
    <button
      type="button"
      class="action"
      disabled={busy !== null}
      title="Скачать файл"
      onclick={() => run('save')}
    >
      <AttachmentGlyph name="download" size={16} />
      <span>Скачать</span>
    </button>
  </div>

  {#if error}
    <p class="error" role="alert">{error}</p>
  {/if}
</div>

<style>
  .card {
    display: flex;
    flex-direction: column;
    gap: 8px;
    min-width: 200px;
    max-width: 320px;
  }

  .head {
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .tile {
    display: inline-flex;
    flex: none;
    align-items: center;
    justify-content: center;
    width: 40px;
    height: 40px;
    border: 1px solid var(--border);
    border-radius: 8px;
    background: var(--surface-2);
    color: var(--muted);
  }

  .body {
    display: flex;
    flex-direction: column;
    gap: 4px;
    min-width: 0;
  }

  .name {
    overflow: hidden;
    color: var(--text);
    font-size: 13px;
    font-weight: 500;
    line-height: 16px;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .meta {
    color: var(--muted);
    font-size: 12px;
    line-height: 16px;
  }

  .actions {
    display: flex;
    gap: 4px;
  }

  .action {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    height: 28px;
    padding: 0 8px;
    border: 1px solid var(--border);
    border-radius: 8px;
    background: transparent;
    color: var(--text);
    font-size: 12px;
    font-weight: 500;
    line-height: 1;
    transition:
      border-color var(--t) var(--ease),
      background-color var(--t) var(--ease);
  }

  .action:hover:not(:disabled) {
    border-color: var(--muted);
    background: var(--surface-2);
  }

  .action:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }

  .action:disabled {
    color: var(--muted);
    opacity: 0.6;
  }

  .error {
    margin: 0;
    color: var(--danger);
    font-size: 12px;
    line-height: 16px;
  }
</style>
