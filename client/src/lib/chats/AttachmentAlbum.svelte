<script lang="ts">
  import type { Attachment } from '../types';
  import AttachmentGlyph from './AttachmentGlyph.svelte';
  import ImageViewer from './ImageViewer.svelte';
  import { downloadProgress, initTransfers, ratio } from './attachment-progress.svelte';
  import {
    ensureCached,
    isCached,
    openAttachment,
    originalUrl,
    thumbnailUrl,
  } from './attachments';

  /**
   * Альбом сообщения: 2 вложения — две колонки, 3+ — сетка из трёх колонок,
   * максимум четыре плитки, на четвёртой — «+N». Одиночное вложение
   * рендерит AttachmentView, сюда не попадает.
   */
  let { attachments }: { attachments: Attachment[] } = $props();

  interface ViewerState {
    src: string;
    alt: string;
    sha: string;
    name: string;
    kind: 'image' | 'video';
  }

  let thumbs = $state<Record<string, string>>({});
  let viewer = $state<ViewerState | null>(null);
  let error = $state('');

  const requested = new Set<string>();

  const visible = $derived(attachments.slice(0, 4));
  const overflow = $derived(Math.max(0, attachments.length - 4));
  const columns = $derived(attachments.length === 2 ? 2 : 3);

  $effect(() => {
    initTransfers();

    for (const attachment of attachments.slice(0, 4)) {
      if (attachment.expired || attachment.kind === 'file') continue;

      const sha = attachment.sha;
      if (requested.has(sha)) continue;
      requested.add(sha);

      if (attachment.kind === 'image' && !isCached(sha)) void ensureCached(sha);

      void thumbnailUrl(sha).then((url) => {
        if (url) thumbs[sha] = url;
      });
    }
  });

  /** Плитка файла без превью: сразу открывает системное приложение. */
  async function openFile(attachment: Attachment): Promise<void> {
    error = '';
    try {
      await openAttachment(attachment.sha);
    } catch (cause) {
      error =
        cause instanceof Error && cause.message ? cause.message : 'Не удалось открыть файл';
    }
  }

  async function openViewer(attachment: Attachment): Promise<void> {
    if (attachment.expired) return;
    if (attachment.kind === 'file') {
      await openFile(attachment);
      return;
    }

    error = '';
    const url = await originalUrl(attachment.sha);
    const src = url ?? thumbs[attachment.sha] ?? null;
    if (!src) {
      error = attachment.kind === 'video' ? 'Видео недоступно' : 'Изображение недоступно';
      return;
    }

    viewer = {
      src,
      alt: attachment.name,
      sha: attachment.sha,
      name: attachment.name,
      kind: attachment.kind,
    };
  }
</script>

<div class="album" style:--columns={columns}>
  {#each visible as attachment, index (attachment.id)}
    {@const progress = attachment.expired ? null : downloadProgress(attachment.sha)}
    {@const bar = ratio(progress)}
    {@const last = index === visible.length - 1 && overflow > 0}
    <button
      type="button"
      class="tile"
      class:expired={attachment.expired}
      title={attachment.name}
      aria-label={attachment.kind === 'video' ? `Видео: ${attachment.name}` : attachment.name}
      onclick={() => openViewer(attachment)}
    >
      {#if !attachment.expired && thumbs[attachment.sha] && attachment.kind !== 'file'}
        <img src={thumbs[attachment.sha]} alt="" loading="lazy" />
      {:else}
        <span class="glyph">
          <AttachmentGlyph
            name={attachment.expired || attachment.kind === 'file' ? 'file' : attachment.kind}
            size={24}
          />
        </span>
      {/if}

      {#if attachment.kind === 'video' && !attachment.expired}
        <span class="play" aria-hidden="true">
          <AttachmentGlyph name="play" size={18} />
        </span>
      {/if}

      {#if last}
        <span class="more" aria-hidden="true">+{overflow}</span>
      {/if}

      {#if bar !== null}
        <span class="load" aria-hidden="true">
          <span class="load-fill" style:transform={`scaleX(${bar})`}></span>
        </span>
      {/if}
    </button>
  {/each}
</div>

{#if error}
  <p class="error" role="alert">{error}</p>
{/if}

{#if viewer}
  <ImageViewer
    src={viewer.src}
    alt={viewer.alt}
    sha={viewer.sha}
    name={viewer.name}
    kind={viewer.kind}
    onclose={() => (viewer = null)}
  />
{/if}

<style>
  .album {
    display: grid;
    grid-template-columns: repeat(var(--columns), minmax(0, 1fr));
    gap: 3px;
    width: 100%;
    overflow: hidden;
    border-radius: 8px;
  }

  .tile {
    position: relative;
    display: flex;
    aspect-ratio: 1;
    align-items: center;
    justify-content: center;
    overflow: hidden;
    padding: 0;
    border: 0;
    background: var(--surface-2);
    color: var(--muted);
    cursor: pointer;
  }

  .tile:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
  }

  .tile.expired {
    cursor: default;
    border: 1px dashed var(--border);
  }

  .tile img {
    width: 100%;
    height: 100%;
    object-fit: cover;
  }

  .glyph {
    display: inline-flex;
    align-items: center;
    justify-content: center;
  }

  .play {
    position: absolute;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 32px;
    height: 32px;
    border-radius: 999px;
    background: color-mix(in srgb, var(--bg) 62%, transparent);
    color: var(--text);
    pointer-events: none;
  }

  .more {
    position: absolute;
    inset: 0;
    display: flex;
    align-items: center;
    justify-content: center;
    background: color-mix(in srgb, var(--bg) 62%, transparent);
    color: var(--text);
    font-size: 16px;
    font-weight: 600;
  }

  .load {
    position: absolute;
    right: 0;
    bottom: 0;
    left: 0;
    height: 2px;
    overflow: hidden;
    background: color-mix(in srgb, var(--accent) 22%, transparent);
  }

  .load-fill {
    display: block;
    width: 100%;
    height: 100%;
    background: var(--accent);
    transform-origin: left center;
  }

  .error {
    margin: 4px 0 0;
    color: var(--danger);
    font-size: 12px;
    line-height: 16px;
  }
</style>
