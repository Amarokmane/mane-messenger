<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import Icon from '../Icon.svelte';
  import type { GifDto } from '../api-types';
  import { transport } from '../transport';
  import type { Attachment } from '../types';
  import { toAttachment } from './attachments';

  let {
    onSelect,
  }: {
    /** Готовое вложение: композер ставит его в очередь и закрывает поповер. */
    onSelect: (attachment: Attachment) => void;
  } = $props();

  type Status = 'loading' | 'ready' | 'empty' | 'error';

  const DEBOUNCE_MS = 350;
  const LIMIT = 24;

  let query = $state('');
  let items = $state<GifDto[]>([]);
  let status = $state<Status>('loading');
  let error = $state('');
  let pendingId = $state<string | null>(null);
  let pickError = $state('');
  let scroller = $state<HTMLElement | null>(null);

  /** Готовые превью и неудачные id; в сети каждый id бывает не больше раза. */
  let previews = $state<Record<string, string>>({});
  let previewFailed = $state<Record<string, boolean>>({});
  const previewLoading = new Set<string>();

  let debounce: ReturnType<typeof setTimeout> | null = null;
  let seq = 0;

  function messageOf(cause: unknown): string {
    const code = (cause as { code?: string } | null)?.code;
    if (code === 'gif_unavailable') return 'GIF временно недоступны';
    if (code === 'local.network') return 'Нет связи с сервером';
    return 'Не удалось загрузить GIF';
  }

  async function search(value: string): Promise<void> {
    const current = ++seq;
    status = 'loading';
    error = '';

    try {
      const list = await transport.gifsSearch(value, LIMIT);
      if (current !== seq) return;
      items = list;
      status = list.length > 0 ? 'ready' : 'empty';
    } catch (cause) {
      if (current !== seq) return;
      error = messageOf(cause);
      status = 'error';
    }
  }

  function onInput(): void {
    if (debounce !== null) clearTimeout(debounce);
    debounce = setTimeout(() => {
      debounce = null;
      void search(query);
    }, DEBOUNCE_MS);
  }

  async function loadPreview(id: string): Promise<void> {
    if (previews[id] || previewFailed[id] || previewLoading.has(id)) return;
    previewLoading.add(id);

    try {
      const url = await transport.gifPreview(id);
      previews = { ...previews, [id]: url };
    } catch {
      previewFailed = { ...previewFailed, [id]: true };
    } finally {
      previewLoading.delete(id);
    }
  }

  /** Превью грузится только когда плитка подходит к видимой области. */
  function lazyPreview(node: HTMLElement, id: string) {
    let current = id;
    let observer: IntersectionObserver | null = null;

    const watch = (): void => {
      observer?.disconnect();
      observer = new IntersectionObserver(
        (entries) => {
          if (!entries.some((entry) => entry.isIntersecting)) return;
          observer?.disconnect();
          observer = null;
          void loadPreview(current);
        },
        { root: scroller, rootMargin: '200px' },
      );
      observer.observe(node);
    };

    watch();

    return {
      update(next: string) {
        if (next === current) return;
        current = next;
        watch();
      },
      destroy() {
        observer?.disconnect();
      },
    };
  }

  async function pick(gif: GifDto): Promise<void> {
    if (pendingId !== null) return;

    pendingId = gif.id;
    pickError = '';

    try {
      const raw = await transport.gifToAttachment(gif.id);
      const attachment = toAttachment(raw);
      if (!attachment) throw new Error('Сервер не вернул вложение');
      onSelect(attachment);
    } catch (cause) {
      pickError = messageOf(cause);
    } finally {
      pendingId = null;
    }
  }

  onMount(() => {
    void search('');
  });

  onDestroy(() => {
    if (debounce !== null) clearTimeout(debounce);
    seq += 1;
  });
</script>

<div class="gif-picker">
  <label class="gif-search">
    <span class="search-icon" aria-hidden="true">
      <Icon name="search" size={14} />
    </span>
    <input
      type="search"
      bind:value={query}
      oninput={onInput}
      placeholder="Поиск GIF"
      aria-label="Поиск GIF"
      autocomplete="off"
      spellcheck="false"
    />
  </label>

  {#if pickError}
    <p class="pick-error" role="alert">{pickError}</p>
  {/if}

  <div class="gif-scroll scroll-area" bind:this={scroller}>
    {#if status === 'loading'}
      <div class="state" role="status">
        <span class="spinner" aria-hidden="true"></span>
        Загрузка…
      </div>
    {:else if status === 'error'}
      <p class="state error" role="alert">{error}</p>
    {:else if status === 'empty'}
      <p class="state">Ничего не найдено</p>
    {:else}
      <div class="gif-grid">
        {#each items as gif (gif.id)}
          <button
            type="button"
            class="gif"
            class:pending={pendingId === gif.id}
            disabled={pendingId !== null}
            title={gif.title || 'GIF'}
            aria-label={gif.title ? `Отправить GIF: ${gif.title}` : 'Отправить GIF'}
            use:lazyPreview={gif.id}
            onclick={() => pick(gif)}
          >
            {#if previews[gif.id]}
              <img src={previews[gif.id]} alt={gif.title || ''} loading="lazy" />
            {:else}
              <span class="skeleton" class:failed={previewFailed[gif.id]}>
                {previewFailed[gif.id] ? 'GIF' : ''}
              </span>
            {/if}

            {#if pendingId === gif.id}
              <span class="pending-layer" aria-hidden="true">
                <span class="spinner"></span>
              </span>
            {/if}
          </button>
        {/each}
      </div>
    {/if}
  </div>

  <p class="powered">Powered by GIPHY</p>
</div>

<style>
  .gif-picker {
    display: flex;
    flex-direction: column;
    height: 100%;
    min-height: 0;
  }

  .gif-search {
    display: flex;
    flex: none;
    align-items: center;
    gap: 6px;
    margin: 8px 8px 6px;
    padding: 0 8px;
    border: 1px solid color-mix(in srgb, var(--border) 82%, var(--surface));
    border-radius: 9px;
    background: var(--surface2);
    color: var(--muted);
  }

  .search-icon {
    display: inline-flex;
    flex: none;
  }

  .gif-search input {
    flex: 1;
    min-width: 0;
    height: 30px;
    padding: 0;
    border: 0;
    background: transparent;
    color: var(--text);
    font-size: 13px;
    outline: none;
  }

  .gif-search input::placeholder {
    color: var(--muted);
  }

  .gif-search:focus-within {
    border-color: color-mix(in srgb, var(--accent) 55%, var(--border));
  }

  .pick-error {
    flex: none;
    margin: 0 8px 6px;
    color: var(--danger, #e5484d);
    font-size: 12px;
    line-height: 1.35;
  }

  .gif-scroll {
    flex: 1;
    min-height: 0;
    padding: 0 8px 8px;
    overflow-y: auto;
    overscroll-behavior: contain;
  }

  .gif-grid {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: 4px;
  }

  .gif {
    position: relative;
    display: block;
    overflow: hidden;
    aspect-ratio: 1;
    padding: 0;
    border: 1px solid color-mix(in srgb, var(--border) 70%, transparent);
    border-radius: 8px;
    background: var(--surface2);
    cursor: pointer;
  }

  .gif img {
    display: block;
    width: 100%;
    height: 100%;
    object-fit: cover;
  }

  .gif:disabled {
    cursor: default;
  }

  .gif:not(:disabled):hover {
    border-color: color-mix(in srgb, var(--accent) 55%, var(--border));
  }

  .gif:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
  }

  .gif.pending {
    opacity: 0.85;
  }

  .skeleton {
    display: flex;
    align-items: center;
    justify-content: center;
    width: 100%;
    height: 100%;
    background: color-mix(in srgb, var(--text) 5%, transparent);
    color: var(--muted);
    font-size: 11px;
    font-weight: 600;
  }

  .skeleton.failed {
    background: color-mix(in srgb, var(--text) 7%, transparent);
  }

  .pending-layer {
    position: absolute;
    inset: 0;
    display: flex;
    align-items: center;
    justify-content: center;
    background: color-mix(in srgb, #000 38%, transparent);
  }

  .state {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 8px;
    min-height: 140px;
    margin: 0;
    color: var(--muted);
    font-size: 13px;
    text-align: center;
  }

  .state.error {
    color: var(--danger, #e5484d);
  }

  .spinner {
    width: 16px;
    height: 16px;
    border: 2px solid color-mix(in srgb, var(--text) 22%, transparent);
    border-top-color: var(--accent);
    border-radius: 50%;
    animation: spin 0.7s linear infinite;
  }

  .powered {
    flex: none;
    margin: 0;
    padding: 0 8px 7px;
    color: var(--muted);
    font-size: 10px;
    font-weight: 600;
    letter-spacing: 0.04em;
    text-align: right;
  }

  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }

  @media (max-width: 390px) {
    .gif-grid {
      grid-template-columns: repeat(2, minmax(0, 1fr));
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .spinner {
      animation-duration: 2s;
    }
  }
</style>
