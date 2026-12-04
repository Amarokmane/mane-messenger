<script lang="ts">
  import type { Attachment } from '../types';
  import AttachmentGlyph from './AttachmentGlyph.svelte';
  import ImageViewer from './ImageViewer.svelte';
  import { downloadProgress, initTransfers, ratio } from './attachment-progress.svelte';
  import { hasTauriBridge } from '../ipc';
  import { cachedGifUrl } from './media-cache';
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
  let {
    attachments,
    onopen,
  }: {
    attachments: Attachment[];
    /** M25: открыть полноэкранный просмотрщик на выбранном вложении. */
    onopen?: (attachment: Attachment) => void;
  } = $props();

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
  const desktop = hasTauriBridge();

  const requested = new Set<string>();

  function onThumbError(attachment: Attachment): void {
    if (attachment.kind !== 'image') return;
    void originalUrl(attachment.sha).then((url) => {
      if (url && thumbs[attachment.sha] !== url) thumbs[attachment.sha] = url;
    });
  }

  const visible = $derived(attachments.length > 9 ? attachments.slice(0, 9) : attachments);
  const overflow = $derived(Math.max(0, attachments.length - 9));
  const layout = $derived(`album-${Math.min(attachments.length, 10)}`);

  $effect(() => {
    initTransfers();

    for (const attachment of visible) {
      if (
        attachment.expired ||
        attachment.kind === 'file' ||
        attachment.kind === 'audio'
      ) {
        continue;
      }

      const sha = attachment.sha;
      if (requested.has(sha)) continue;
      requested.add(sha);

      if (attachment.kind === 'image' && !isCached(sha)) void ensureCached(sha);

      if (attachment.mime === 'image/gif' && !desktop) {
        // GIF: локальный кэш браузера, чтобы играл и после суток на сервере.
        void cachedGifUrl(sha).then((url) => {
          if (url) thumbs[sha] = url;
        });
      } else if (attachment.mime === 'image/gif' || !attachment.thumb) {
        // GIF должен анимироваться, а без превью иначе будет пустая плитка.
        void originalUrl(sha).then((url) => {
          if (url) thumbs[sha] = url;
        });
      } else {
        void thumbnailUrl(sha).then((url) => {
          if (url) thumbs[sha] = url;
        });
      }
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
    if (attachment.kind === 'file' || attachment.kind === 'audio') {
      await openFile(attachment);
      return;
    }

    if (onopen) {
      onopen(attachment);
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

<div class="album {layout}">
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
        <img src={thumbs[attachment.sha]} alt="" loading="lazy" onerror={() => onThumbError(attachment)} />
      {:else}
        <span class="glyph">
          <AttachmentGlyph
            name={attachment.expired || attachment.kind === 'file' || attachment.kind === 'audio'
              ? 'file'
              : attachment.kind}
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
    grid-auto-rows: minmax(0, 1fr);
    gap: 4px;
    width: 100%;
    max-height: 520px;
    overflow: hidden;
    border-radius: var(--radius-album);
  }

  @media (max-width: 640px) {
    .album {
      gap: 3px;
      max-height: 360px;
      border-radius: 12px;
    }
  }

  /* 2 — две колонки, один ряд. */
  .album-2 {
    grid-template-columns: repeat(2, minmax(0, 1fr));
    aspect-ratio: 2 / 1;
  }

  /* 3 — первая плитка на два ряда слева. */
  .album-3 {
    grid-template-columns: repeat(2, minmax(0, 1fr));
    grid-template-rows: repeat(2, minmax(0, 1fr));
    aspect-ratio: 1 / 1;
  }

  .album-3 .tile:first-child {
    grid-row: span 2;
  }

  /* 4 — 2 × 2. */
  .album-4 {
    grid-template-columns: repeat(2, minmax(0, 1fr));
    aspect-ratio: 1 / 1;
  }

  /* 5 — 2 больших сверху, 3 снизу. */
  .album-5 {
    grid-template-columns: repeat(6, minmax(0, 1fr));
    grid-template-rows: 3fr 2fr;
    aspect-ratio: 6 / 5;
  }

  .album-5 .tile:nth-child(-n + 2) {
    grid-column: span 3;
  }

  .album-5 .tile:nth-child(n + 3) {
    grid-column: span 2;
  }

  /* 6 — 3 × 2. */
  .album-6 {
    grid-template-columns: repeat(3, minmax(0, 1fr));
    aspect-ratio: 3 / 2;
  }

  /* 7 — 3 сверху, 4 снизу; без пустых ячеек. */
  .album-7 {
    grid-template-columns: repeat(12, minmax(0, 1fr));
    grid-template-rows: 4fr 3fr;
    aspect-ratio: 12 / 7;
  }

  .album-7 .tile:nth-child(-n + 3) {
    grid-column: span 4;
  }

  .album-7 .tile:nth-child(n + 4) {
    grid-column: span 3;
  }

  /* 8 — 3 сверху, 5 снизу. */
  .album-8 {
    grid-template-columns: repeat(15, minmax(0, 1fr));
    grid-template-rows: 5fr 3fr;
    aspect-ratio: 15 / 8;
  }

  .album-8 .tile:nth-child(-n + 3) {
    grid-column: span 5;
  }

  .album-8 .tile:nth-child(n + 4) {
    grid-column: span 3;
  }

  /* 9 и 10+ — 3 × 3. */
  .album-9,
  .album-10 {
    grid-template-columns: repeat(3, minmax(0, 1fr));
    aspect-ratio: 1 / 1;
  }

  .tile {
    position: relative;
    display: flex;
    align-items: center;
    justify-content: center;
    overflow: hidden;
    min-height: 0;
    height: 100%;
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
    top: 50%;
    left: 50%;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 40px;
    height: 40px;
    border: 1px solid color-mix(in srgb, var(--text) 18%, transparent);
    border-radius: 999px;
    background: color-mix(in srgb, var(--bg) 55%, transparent);
    -webkit-backdrop-filter: blur(6px);
    backdrop-filter: blur(6px);
    color: var(--text);
    pointer-events: none;
    transform: translate(-50%, -50%);
    transition: background-color var(--t) var(--ease);
  }

  @media (hover: hover) {
    .tile:hover .play {
      background: color-mix(in srgb, var(--accent) 62%, transparent);
      color: var(--accent-text);
    }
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
