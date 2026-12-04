<script lang="ts">
  import type { Attachment, StickerRef } from '../types';
  import { ensureCached, originalUrl } from './attachments';

  let {
    sticker,
    attachment = null,
    compact = false,
    onopen,
  }: {
    sticker: StickerRef;
    /** Вложение сообщения: даёт полный файл для просмотрщика. */
    attachment?: Attachment | null;
    /** В пересылке и цитате — меньше. */
    compact?: boolean;
    onopen?: (attachment: Attachment) => void;
  } = $props();

  let url = $state<string | null>(null);
  let failed = $state(false);

  $effect(() => {
    const sha = attachment?.sha ?? sticker.blobSha;
    let cancelled = false;
    url = null;
    failed = false;

    void originalUrl(sha).then((source) => {
      if (cancelled) return;
      if (!source) {
        failed = true;
        return;
      }
      url = source;
      void ensureCached(sha);
    });

    return () => {
      cancelled = true;
    };
  });

  const size = $derived(compact ? 96 : 160);

  function open(): void {
    if (attachment) onopen?.(attachment);
  }
</script>

{#if url}
  <button
    type="button"
    class="sticker"
    class:compact
    style:--sticker-size={`${size}px`}
    title="Стикер"
    aria-label="Стикер"
    onclick={(event) => {
      event.stopPropagation();
      open();
    }}
  >
    <img src={url} alt="Стикер" draggable="false" />
  </button>
{:else}
  <span
    class="sticker placeholder"
    class:compact
    style:--sticker-size={`${size}px`}
    aria-label="Стикер"
  >
    {failed ? 'Стикер недоступен' : 'Стикер'}
  </span>
{/if}

<style>
  .sticker {
    display: inline-flex;
    flex: none;
    align-items: center;
    justify-content: center;
    width: var(--sticker-size);
    height: var(--sticker-size);
    padding: 0;
    border: 0;
    background: none;
    color: var(--muted);
    cursor: zoom-in;
  }

  .sticker img {
    width: 100%;
    height: 100%;
    object-fit: contain;
    user-select: none;
  }

  .sticker.placeholder {
    border: 1px dashed var(--border);
    border-radius: 10px;
    font-size: 11px;
    text-align: center;
    cursor: default;
  }

  @media (max-width: 640px) {
    .sticker:not(.compact):not(.placeholder) {
      width: 128px;
      height: 128px;
    }
  }
</style>
