<script lang="ts">
  import { hasTauriBridge } from '../ipc';
  import type { Attachment } from '../types';
  import AttachmentGlyph from './AttachmentGlyph.svelte';
  import AttachmentProgress from './AttachmentProgress.svelte';
  import FileCard from './FileCard.svelte';
  import ImageViewer from './ImageViewer.svelte';
  import VoiceMessage from './VoiceMessage.svelte';
  import { downloadProgress, initTransfers, ratio } from './attachment-progress.svelte';
  import {
    ensureCached,
    isCached,
    localPath,
    openAttachment,
    originalUrl,
    thumbnailUrl,
  } from './attachments';
  import { cachedGifUrl } from './media-cache';

  let {
    attachment,
    onopen,
  }: {
    attachment: Attachment;
    /** M25: открыть полноэкранный просмотрщик. Без колбэка — встроенный просмотр. */
    onopen?: (attachment: Attachment) => void;
  } = $props();

  /** В браузере локального кэша нет: истёкший файл только помечается. */
  const desktop = hasTauriBridge();

  let thumb = $state<string | null>(null);
  let original = $state<string | null>(null);
  let localCopy = $state<string | null>(null);
  let viewer = $state(false);
  let error = $state('');

  $effect(() => {
    const sha = attachment.sha;
    const kind = attachment.kind;
    const expired = attachment.expired;
    const gif = attachment.mime === 'image/gif';

    thumb = null;
    original = null;
    localCopy = null;
    viewer = false;
    error = '';

    if (expired) {
      // Сервер уже удалил GIF, но браузер мог сохранить его локально.
      if (gif && !desktop) {
        void cachedGifUrl(sha).then((url) => {
          if (attachment.sha !== sha) return;
          if (url) original = url;
          else error = 'Файл больше не хранится на сервере';
        });
      }
      void localPath(sha).then((path) => {
        if (attachment.sha !== sha) return;
        localCopy = path;
      });
      return;
    }

    initTransfers();

    if (kind === 'image') {
      if (attachment.thumb) {
        void thumbnailUrl(sha).then((url) => {
          if (attachment.sha !== sha) return;
          thumb = url;
        });
      }
      // GIF должен анимироваться: показываем оригинал, превью остаётся заглушкой.
      if (gif && !desktop) {
        void cachedGifUrl(sha).then((url) => {
          if (attachment.sha !== sha) return;
          if (url) original = url;
          else if (!attachment.thumb) error = 'Изображение недоступно';
        });
      } else if (gif || !attachment.thumb) {
        void originalUrl(sha).then((url) => {
          if (attachment.sha !== sha) return;
          if (url) original = url;
          else if (!attachment.thumb) error = 'Изображение недоступно';
        });
      }
      if (!isCached(sha)) {
        void ensureCached(sha);
      }
    } else if (kind === 'video') {
      void originalUrl(sha).then((url) => {
        if (attachment.sha !== sha) return;
        original = url;
        if (!url) error = 'Видео недоступно';
      });
    }
  });

  const progress = $derived(attachment.expired ? null : downloadProgress(attachment.sha));
  const bar = $derived(ratio(progress));

  function reason(cause: unknown): string {
    return cause instanceof Error && cause.message ? cause.message : 'Не удалось открыть файл';
  }

  async function openViewer(): Promise<void> {
    // Протухший GIF остаётся только в локальном кэше и в список медиа не входит.
    if (onopen && !attachment.expired) {
      onopen(attachment);
      return;
    }

    viewer = true;
    if (original) return;

    const url = await originalUrl(attachment.sha);
    if (url) original = url;
  }

  async function openLocal(): Promise<void> {
    error = '';
    try {
      await openAttachment(attachment.sha);
    } catch (cause) {
      error = reason(cause);
    }
  }

  /** Превью могло не сохраниться на сервере: пробуем оригинал. */
  function onImageError(): void {
    if (thumb) {
      thumb = null;
      void originalUrl(attachment.sha).then((url) => {
        if (url) original = url;
        else error = 'Изображение недоступно';
      });
      return;
    }
    error = 'Изображение недоступно';
  }
</script>

{#if attachment.expired}
  {#if !desktop && attachment.mime === 'image/gif' && original}
    <button
      type="button"
      class="media-button"
      title="Открыть изображение"
      aria-label="Открыть сохранённый GIF на весь экран"
      onclick={openViewer}
    >
      <img class="media" src={original} alt={attachment.name} />
    </button>
    <p class="browser-note">Сохранено на этом устройстве</p>
  {:else}
    <div class="expired">
      <p class="expired-text">Файл больше не хранится на сервере</p>
      {#if desktop}
        {#if localCopy}
          <button type="button" class="local" onclick={openLocal}>Открыть локальную копию</button>
        {/if}
      {:else}
        <p class="browser-note">Доступно в приложении</p>
      {/if}
      {#if error}
        <p class="error" role="alert">{error}</p>
      {/if}
    </div>
  {/if}
{:else if attachment.kind === 'image'}
  {#if thumb || original}
    <button
      type="button"
      class="media-button"
      title="Открыть изображение"
      aria-label="Открыть изображение на весь экран"
      onclick={openViewer}
    >
      <img class="media" src={original ?? thumb} alt={attachment.name} onerror={onImageError} />
      {#if progress}
        <span class="bar"><AttachmentProgress value={bar} label="Загрузка изображения" /></span>
      {/if}
    </button>
  {:else}
    <div class="placeholder" aria-label={error || 'Изображение загружается'}>
      <AttachmentGlyph name="image" size={24} />
      {#if error}
        <span class="placeholder-text">{error}</span>
      {/if}
      {#if progress}
        <span class="bar"><AttachmentProgress value={bar} label="Загрузка изображения" /></span>
      {/if}
    </div>
  {/if}
{:else if attachment.kind === 'audio'}
  <VoiceMessage {attachment} />
{:else if attachment.kind === 'video'}
  {#if original}
    <div class="video-wrap">
      <!-- svelte-ignore a11y_media_has_caption -->
      <video
        class="media video"
        src={original}
        controls
        preload="metadata"
        ondblclick={openViewer}
      ></video>
      <button
        type="button"
        class="expand"
        title="Открыть видео"
        aria-label="Открыть видео на весь экран"
        onclick={openViewer}
      >
        <AttachmentGlyph name="open" size={15} />
      </button>
      {#if progress}
        <span class="bar"><AttachmentProgress value={bar} label="Загрузка видео" /></span>
      {/if}
    </div>
  {:else}
    <div class="placeholder" aria-label="Видео загружается">
      <AttachmentGlyph name="video" size={24} />
      <span class="placeholder-text">{error || 'Видео загружается'}</span>
      {#if progress}
        <span class="bar"><AttachmentProgress value={bar} label="Загрузка видео" /></span>
      {/if}
    </div>
  {/if}
{:else}
  <FileCard {attachment} />
{/if}

{#if viewer && (original || thumb)}
  <ImageViewer
    src={original ?? thumb ?? ''}
    alt={attachment.name}
    sha={attachment.sha}
    name={attachment.name}
    onclose={() => (viewer = false)}
  />
{/if}

<style>
  .media {
    display: block;
    width: 280px;
    max-width: 100%;
    max-height: 320px;
    border-radius: 8px;
    object-fit: contain;
    background: var(--bg);
  }

  .media-button {
    position: relative;
    display: block;
    overflow: hidden;
    padding: 0;
    border: 0;
    border-radius: 8px;
    background: none;
    cursor: zoom-in;
  }

  .media-button:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }

  .video-wrap {
    position: relative;
    width: 280px;
    max-width: 100%;
  }

  .expand {
    position: absolute;
    top: 8px;
    right: 8px;
    display: flex;
    align-items: center;
    justify-content: center;
    width: 30px;
    height: 30px;
    border: 0;
    border-radius: 8px;
    background: rgba(8, 9, 12, 0.62);
    color: #fff;
    cursor: pointer;
    opacity: 0;
    transition: opacity 120ms ease;
  }

  .video-wrap:hover .expand,
  .expand:focus-visible {
    opacity: 1;
  }

  .expand:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }

  /* На тач-устройствах наведения нет: кнопка видна всегда. */
  @media (hover: none) {
    .expand {
      opacity: 1;
    }
  }

  .video {
    width: 100%;
  }

  .bar {
    position: absolute;
    right: 0;
    bottom: 0;
    left: 0;
  }

  .placeholder {
    position: relative;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 8px;
    width: 240px;
    max-width: 100%;
    height: 152px;
    overflow: hidden;
    border: 1px solid var(--border);
    border-radius: 8px;
    background: var(--surface-2);
    color: var(--muted);
  }

  .placeholder-text {
    font-size: 12px;
    line-height: 16px;
  }

  .expired {
    display: flex;
    flex-direction: column;
    gap: 8px;
    max-width: 320px;
    padding: 8px;
    border: 1px dashed var(--border);
    border-radius: 8px;
    background: var(--surface-2);
  }

  .expired-text {
    margin: 0;
    color: var(--text);
    font-size: 13px;
    line-height: 18px;
  }

  .browser-note {
    margin: 0;
    color: var(--muted);
    font-size: 12px;
    line-height: 16px;
  }

  .local {
    align-self: flex-start;
    height: 28px;
    padding: 0 8px;
    border: 1px solid var(--border);
    border-radius: 8px;
    background: transparent;
    color: var(--text);
    font-size: 12px;
    font-weight: 500;
    line-height: 1;
  }

  .local:hover {
    border-color: var(--muted);
  }

  .local:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }

  .error {
    margin: 0;
    color: var(--danger);
    font-size: 12px;
    line-height: 16px;
  }
</style>
