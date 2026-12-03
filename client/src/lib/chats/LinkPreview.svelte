<script lang="ts" module>
  import type { LinkPreviewDto } from '../api-types';
  import { transport } from '../transport';

  /**
   * Один запрос на URL за сессию: промис кладётся в кэш сразу, поэтому
   * несколько сообщений с одной ссылкой не дублируют сеть.
   */
  const cache = new Map<string, Promise<LinkPreviewDto | null>>();

  function loadPreview(url: string): Promise<LinkPreviewDto | null> {
    const cached = cache.get(url);
    if (cached) return cached;

    const pending = transport.linkPreview(url).catch(() => null);
    cache.set(url, pending);
    return pending;
  }
</script>

<script lang="ts">
  import { hostOf, isHttpUrl } from './linkify';

  let {
    url,
    onopen,
  }: {
    url: string;
    /** Открыть ссылку: браузер — вкладка, Tauri — системный браузер. */
    onopen: (url: string) => void;
  } = $props();

  let preview = $state<LinkPreviewDto | null>(null);
  let imageFailed = $state(false);

  const siteLabel = $derived(preview?.site_name?.trim() || hostOf(preview?.url ?? url));
  const target = $derived(
    preview && isHttpUrl(preview.url) ? preview.url : url,
  );

  $effect(() => {
    const current = url;
    let alive = true;

    preview = null;
    imageFailed = false;

    void loadPreview(current).then((value) => {
      if (alive) preview = value;
    });

    return () => {
      alive = false;
    };
  });

  function open(event: MouseEvent): void {
    event.stopPropagation();
    onopen(target);
  }
</script>

{#if preview}
  <button
    type="button"
    class="preview"
    title={target}
    aria-label="Открыть ссылку: {preview.title ?? siteLabel}"
    onclick={open}
  >
    {#if preview.image_url && !imageFailed}
      <img
        class="image"
        src={preview.image_url}
        alt=""
        loading="lazy"
        referrerpolicy="no-referrer"
        onerror={() => {
          imageFailed = true;
        }}
      />
    {/if}
    <span class="body">
      <span class="site">{siteLabel}</span>
      {#if preview.title}
        <span class="title">{preview.title}</span>
      {/if}
      {#if preview.description}
        <span class="desc">{preview.description}</span>
      {/if}
    </span>
  </button>
{/if}

<style>
  .preview {
    display: flex;
    flex-direction: column;
    width: 100%;
    max-width: 100%;
    min-width: 0;
    margin: 6px 0 0;
    padding: 0;
    overflow: hidden;
    border: 1px solid color-mix(in srgb, var(--border) 78%, var(--surface));
    border-radius: 10px;
    background: color-mix(in srgb, var(--surface) 55%, transparent);
    color: inherit;
    font: inherit;
    text-align: left;
    cursor: pointer;
    transition:
      border-color var(--t) var(--ease),
      background-color var(--t) var(--ease);
  }

  .preview:hover {
    border-color: color-mix(in srgb, var(--accent) 42%, var(--border));
    background: color-mix(in srgb, var(--surface) 75%, transparent);
  }

  .preview:focus-visible {
    outline: 2px solid color-mix(in srgb, var(--accent) 70%, transparent);
    outline-offset: 1px;
  }

  .image {
    display: block;
    width: 100%;
    max-height: 180px;
    object-fit: cover;
    background: var(--surface-2);
  }

  .body {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
    padding: 8px 10px 9px;
  }

  .site {
    overflow: hidden;
    color: var(--muted);
    font-size: 11px;
    font-weight: 600;
    line-height: 1.3;
    text-overflow: ellipsis;
    text-transform: lowercase;
    white-space: nowrap;
  }

  .title {
    display: -webkit-box;
    overflow: hidden;
    color: var(--text);
    font-size: 13px;
    font-weight: 600;
    line-height: 1.35;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 2;
    line-clamp: 2;
  }

  .desc {
    display: -webkit-box;
    overflow: hidden;
    color: var(--muted);
    font-size: 12px;
    line-height: 1.4;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    overflow-wrap: anywhere;
  }

  @media (max-width: 560px) {
    .image {
      max-height: 150px;
    }
  }
</style>
