<script lang="ts">
  import { onMount } from 'svelte';
  import Icon from '../Icon.svelte';
  import AttachmentGlyph from './AttachmentGlyph.svelte';
  import { saveAttachment } from './attachments';
  import VideoPlayer from './VideoPlayer.svelte';

  let {
    src,
    alt,
    sha = null,
    name = 'image',
    kind = 'image',
    onclose,
  }: {
    src: string;
    alt: string;
    sha?: string | null;
    name?: string;
    kind?: 'image' | 'video';
    onclose: () => void;
  } = $props();

  let closeButton = $state<HTMLButtonElement | null>(null);
  let saving = $state(false);
  let saveError = $state('');

  async function save(): Promise<void> {
    if (!sha || saving) return;
    saving = true;
    saveError = '';
    try {
      await saveAttachment(sha, name);
    } catch (cause) {
      saveError = cause instanceof Error && cause.message ? cause.message : 'Не удалось сохранить';
    } finally {
      saving = false;
    }
  }

  function onKeydown(event: KeyboardEvent): void {
    if (event.key === 'Escape') {
      event.preventDefault();
      onclose();
    }
  }

  onMount(() => {
    const previous = document.body.style.overflow;
    document.body.style.overflow = 'hidden';
    closeButton?.focus();

    const onBack = (event: Event): void => {
      event.preventDefault();
      onclose();
    };
    window.addEventListener('mm-back', onBack);

    return () => {
      window.removeEventListener('mm-back', onBack);
      document.body.style.overflow = previous;
    };
  });
</script>

<svelte:window onkeydown={onKeydown} />

<div class="overlay" role="dialog" aria-modal="true" aria-label={alt}>
  <button type="button" class="backdrop" aria-label="Закрыть просмотр" onclick={onclose}></button>
  {#if kind === 'video'}
    <div class="video-view">
      <VideoPlayer {src} name={alt} />
    </div>
  {:else}
    <img class="image" {src} {alt} />
  {/if}
  {#if sha}
    <div class="save-wrap">
      <button type="button" class="save" disabled={saving} onclick={save}>
        <AttachmentGlyph name="download" size={16} />
        <span>{saving ? 'Сохраняем…' : 'Сохранить'}</span>
      </button>
      {#if saveError}<span class="save-error">{saveError}</span>{/if}
    </div>
  {/if}
  <button
    bind:this={closeButton}
    type="button"
    class="close"
    title="Закрыть (Esc)"
    aria-label="Закрыть просмотр"
    onclick={onclose}
  >
    <Icon name="close" size={20} />
  </button>
</div>

<style>
  .overlay {
    position: fixed;
    inset: 0;
    z-index: 60;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 24px;
    background: color-mix(in srgb, var(--bg) 92%, transparent);
  }

  .backdrop {
    position: absolute;
    inset: 0;
    border: 0;
    background: transparent;
    cursor: default;
  }

  .image {
    position: relative;
    max-width: min(100%, 1280px);
    max-height: 100%;
    border-radius: var(--radius);
    object-fit: contain;
  }

  .video-view {
    position: relative;
    width: min(100%, 1280px);
    height: 100%;
    max-height: 100%;
    border-radius: var(--radius);
    overflow: hidden;
  }

  .save-wrap {
    position: absolute;
    right: 16px;
    bottom: 16px;
    display: flex;
    flex-direction: column;
    align-items: flex-end;
    gap: 6px;
  }

  .save {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    height: 36px;
    padding: 0 12px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
    color: var(--text);
    font: inherit;
    font-size: 13px;
    cursor: pointer;
  }

  .save:hover:not(:disabled) {
    background: var(--surface-2);
  }

  .save:disabled {
    opacity: 0.6;
    cursor: default;
  }

  .save-error {
    color: var(--danger);
    font-size: 12px;
  }

  .close {
    position: absolute;
    top: 16px;
    right: 16px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 36px;
    height: 36px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
    color: var(--text);
    transition:
      background-color var(--t) var(--ease),
      border-color var(--t) var(--ease);
  }

  .close:hover {
    border-color: var(--muted);
  }

  .close:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }
</style>
