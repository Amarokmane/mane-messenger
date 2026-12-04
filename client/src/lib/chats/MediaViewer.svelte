<script lang="ts">
  import { onDestroy, onMount, tick } from 'svelte';
  import { hasTauriBridge } from '../ipc';
  import type { Message } from '../types';
  import AttachmentGlyph from './AttachmentGlyph.svelte';
  import { formatSize, openAttachment, originalUrl, saveAttachment, thumbnailUrl } from './attachments';
  import { cachedGifUrl } from './media-cache';
  import { mediaItemsOf, mediaKey, type MediaItem } from './media-viewer';

  /**
   * M25: полноэкранный просмотрщик фото и видео с перелистыванием.
   *
   * Список строится из живого массива сообщений, поэтому догрузка старых
   * страниц и удаление сообщений сразу видны без переоткрытия. Текущий
   * элемент хранится ключом, а не индексом: вставка сообщений сверху не
   * сдвигает то, что открыто.
   */
  let {
    messages,
    startMessageId,
    startAttachmentId,
    hasolder = false,
    onclose,
    onrequestolder,
  }: {
    messages: Message[];
    startMessageId: string;
    startAttachmentId: string;
    hasolder?: boolean;
    onclose: () => void;
    onrequestolder?: () => Promise<boolean>;
  } = $props();

  const desktop = hasTauriBridge();
  // Стартовое вложение фиксируется на момент открытия: просмотрщик монтируется заново.
  // svelte-ignore state_referenced_locally
  const startKey = mediaKey(startMessageId, startAttachmentId);

  const items = $derived(mediaItemsOf(messages));
  let currentKey = $state(startKey);
  let lastIndex = $state(0);
  let scale = $state(1);
  let tx = $state(0);
  let ty = $state(0);
  const zoomed = $derived(scale > 1.01);
  const mediaTransform = $derived(`translate3d(${tx}px, ${ty}px, 0) scale(${scale})`);
  let actionError = $state('');
  let busy = $state(false);
  let videoEl = $state<HTMLVideoElement | null>(null);
  let closeButton = $state<HTMLButtonElement | null>(null);

  const index = $derived.by(() => {
    const found = items.findIndex((item) => item.key === currentKey);
    if (found >= 0) return found;
    return Math.min(lastIndex, Math.max(0, items.length - 1));
  });
  const current: MediaItem | null = $derived(items[index] ?? null);
  const canPrev = $derived(index > 0 || (Boolean(onrequestolder) && hasolder));
  const canNext = $derived(index < items.length - 1);

  interface MediaSource {
    full?: string;
    thumb?: string | null;
    failed?: boolean;
  }

  const sourceMap = new Map<string, MediaSource>();
  const pending = new Set<string>();
  let sourceVersion = $state(0);
  let alive = true;
  let closing = false;

  function sourceOf(item: MediaItem | null): MediaSource | undefined {
    // Читаем версию, чтобы шаблон перерисовался после асинхронной загрузки.
    void sourceVersion;
    return item ? sourceMap.get(item.key) : undefined;
  }

  function patch(key: string, next: MediaSource): void {
    sourceMap.set(key, { ...sourceMap.get(key), ...next });
    sourceVersion += 1;
  }

  async function loadThumb(item: MediaItem): Promise<void> {
    if (!item.attachment.thumb) return;
    const key = item.key;
    const slot = `t:${key}`;
    if (pending.has(slot) || sourceMap.get(key)?.thumb !== undefined) return;

    pending.add(slot);
    try {
      const url = await thumbnailUrl(item.attachment.sha);
      if (!alive) return;
      patch(key, { thumb: url });
    } finally {
      pending.delete(slot);
    }
  }

  async function loadFull(item: MediaItem): Promise<void> {
    const key = item.key;
    const slot = `f:${key}`;
    const existing = sourceMap.get(key);
    if (pending.has(slot) || existing?.full) return;

    pending.add(slot);
    try {
      const sha = item.attachment.sha;
      let url: string | null = null;

      // GIF в браузере живёт ещё сутки после удаления серверного блоба:
      // сначала смотрим IndexedDB, потом сеть.
      if (item.attachment.mime === 'image/gif' && !desktop) {
        url = await cachedGifUrl(sha);
      }

      // blobUrl в Tauri сам проверяет локальный кэш и качает только недостающее.
      if (!url) url = await originalUrl(sha);

      if (!alive) return;
      if (url) patch(key, { full: url, failed: false });
      else patch(key, { failed: true });
    } finally {
      pending.delete(slot);
    }
  }

  function stopVideo(): void {
    if (!videoEl) return;
    videoEl.pause();
  }

  function close(): void {
    stopVideo();
    if (closing) return;
    closing = true;
    onclose();
  }

  async function go(delta: number): Promise<void> {
    if (busy || items.length === 0) return;

    stopVideo();
    resetZoom();
    actionError = '';

    let at = items.findIndex((item) => item.key === currentKey);
    if (at < 0) at = index;

    if (delta < 0 && at === 0 && onrequestolder && hasolder) {
      busy = true;
      try {
        const added = await onrequestolder();
        if (added) await tick();
      } catch {
        /* догрузка не удалась — остаёмся на первом элементе */
      } finally {
        busy = false;
      }
      if (!alive) return;
    }

    const list = items;
    const from = list.findIndex((item) => item.key === currentKey);
    let target: MediaItem | undefined;

    if (from >= 0) {
      target = list[from + delta] ?? (delta < 0 ? list[0] : list[list.length - 1]);
    } else {
      target = list[Math.min(index, list.length - 1)];
    }

    if (!target || target.key === currentKey) return;
    currentKey = target.key;
    lastIndex = Math.max(0, list.findIndex((item) => item.key === target.key));
  }

  async function download(): Promise<void> {
    const item = current;
    if (!item) return;

    actionError = '';
    try {
      if (desktop) {
        await saveAttachment(item.attachment.sha, item.attachment.name);
        return;
      }

      const source = sourceOf(item)?.full;
      if (!source) {
        actionError = 'Файл ещё загружается';
        return;
      }
      const link = document.createElement('a');
      link.href = source;
      link.download = item.attachment.name;
      link.rel = 'noopener';
      link.click();
    } catch (cause) {
      actionError = cause instanceof Error && cause.message ? cause.message : 'Не удалось скачать';
    }
  }

  async function open(): Promise<void> {
    const item = current;
    if (!item) return;

    actionError = '';
    try {
      if (desktop) {
        await openAttachment(item.attachment.sha);
        return;
      }

      const source = sourceOf(item)?.full;
      if (!source) {
        actionError = 'Файл ещё загружается';
        return;
      }
      window.open(source, '_blank', 'noopener,noreferrer');
    } catch (cause) {
      actionError = cause instanceof Error && cause.message ? cause.message : 'Не удалось открыть';
    }
  }

  function onKeydown(event: KeyboardEvent): void {
    if (event.defaultPrevented) return;

    if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      close();
      return;
    }

    // В фокусе видео стрелки должны перематывать, а не листать.
    if (typeof HTMLVideoElement !== 'undefined' && event.target instanceof HTMLVideoElement) return;
    const tag = (event.target as HTMLElement | null)?.tagName;
    if (tag === 'INPUT' || tag === 'TEXTAREA') return;

    if (event.key === 'ArrowLeft') {
      event.preventDefault();
      event.stopPropagation();
      void go(-1);
      return;
    }

    if (event.key === 'ArrowRight') {
      event.preventDefault();
      event.stopPropagation();
      void go(1);
    }
  }

  /* ── Свайп, пинч и панорамирование ─────────────────────────────────────── */

  const MIN_SCALE = 1;
  const MAX_SCALE = 5;
  const pointers = new Map<number, { x: number; y: number }>();

  let startX = 0;
  let startY = 0;
  let swiping = false;

  let panning = false;
  let panStartX = 0;
  let panStartY = 0;
  let panX = 0;
  let panY = 0;

  let pinching = $state(false);
  let pinchDistance = 1;
  let pinchFromScale = 1;
  let pinchFromX = 0;
  let pinchFromY = 0;
  let pinchMidX = 0;
  let pinchMidY = 0;

  function clamp(value: number, min: number, max: number): number {
    return Math.max(min, Math.min(max, value));
  }

  function distance(a: { x: number; y: number }, b: { x: number; y: number }): number {
    return Math.hypot(a.x - b.x, a.y - b.y);
  }

  function midpoint(a: { x: number; y: number }, b: { x: number; y: number }) {
    return { x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 };
  }

  function resetZoom(): void {
    scale = 1;
    tx = 0;
    ty = 0;
    pointers.clear();
    swiping = false;
    panning = false;
    pinching = false;
  }

  function toggleZoom(): void {
    if (scale > 1.01) {
      resetZoom();
      return;
    }
    scale = 2.5;
    tx = 0;
    ty = 0;
  }

  function clampPan(): void {
    const limitX = ((scale - 1) * window.innerWidth) / 2;
    const limitY = ((scale - 1) * window.innerHeight) / 2;
    tx = clamp(tx, -limitX, limitX);
    ty = clamp(ty, -limitY, limitY);
  }

  function onPointerDown(event: PointerEvent): void {
    if (event.pointerType === 'mouse') return;
    if ((event.target as HTMLElement | null)?.closest('video, button, a')) return;

    pointers.set(event.pointerId, { x: event.clientX, y: event.clientY });
    (event.currentTarget as HTMLElement | null)?.setPointerCapture?.(event.pointerId);

    if (pointers.size >= 2) {
      const [a, b] = [...pointers.values()];
      const mid = midpoint(a, b);
      pinching = true;
      swiping = false;
      panning = false;
      pinchDistance = Math.max(1, distance(a, b));
      pinchFromScale = scale;
      pinchFromX = tx;
      pinchFromY = ty;
      pinchMidX = mid.x;
      pinchMidY = mid.y;
      return;
    }

    if (scale > 1.01) {
      panning = true;
      swiping = false;
      panStartX = event.clientX;
      panStartY = event.clientY;
      panX = tx;
      panY = ty;
      return;
    }

    swiping = true;
    startX = event.clientX;
    startY = event.clientY;
  }

  function onPointerMove(event: PointerEvent): void {
    if (!pointers.has(event.pointerId)) return;
    pointers.set(event.pointerId, { x: event.clientX, y: event.clientY });

    if (pinching && pointers.size >= 2) {
      const [a, b] = [...pointers.values()];
      const mid = midpoint(a, b);
      const next = clamp(
        pinchFromScale * (distance(a, b) / pinchDistance),
        MIN_SCALE,
        MAX_SCALE,
      );
      const ratio = next / pinchFromScale;
      const centerX = window.innerWidth / 2;
      const centerY = window.innerHeight / 2;

      // Держим точку между пальцами на месте при изменении масштаба.
      tx = pinchFromX + (mid.x - pinchMidX) + (pinchMidX - centerX) * (1 - ratio);
      ty = pinchFromY + (mid.y - pinchMidY) + (pinchMidY - centerY) * (1 - ratio);
      scale = next;
      event.preventDefault();
      return;
    }

    if (panning) {
      tx = panX + (event.clientX - panStartX);
      ty = panY + (event.clientY - panStartY);
      clampPan();
      event.preventDefault();
    }
  }

  function onPointerUp(event: PointerEvent): void {
    pointers.delete(event.pointerId);

    if (pointers.size === 0) {
      pinching = false;
      panning = false;
      if (scale < 1.05) {
        resetZoom();
      } else {
        clampPan();
      }
      if (!swiping) return;
    } else if (pointers.size === 1) {
      pinching = false;
      if (scale > 1.01) {
        const [left] = [...pointers.values()];
        panning = true;
        panStartX = left.x;
        panStartY = left.y;
        panX = tx;
        panY = ty;
      }
    }

    if (!swiping) return;
    swiping = false;
    if (scale > 1.01) return;

    const dx = event.clientX - startX;
    const dy = event.clientY - startY;
    if (Math.abs(dx) < 48 || Math.abs(dx) < Math.abs(dy) * 1.2) return;
    void go(dx < 0 ? 1 : -1);
  }

  function onPointerCancel(event: PointerEvent): void {
    pointers.delete(event.pointerId);
    swiping = false;
    panning = false;
    pinching = false;
    if (scale < 1.05) resetZoom();
  }

  function onWheel(event: WheelEvent): void {
    if (event.deltaY === 0) return;
    event.preventDefault();

    const next = clamp(scale * (event.deltaY < 0 ? 1.12 : 0.89), MIN_SCALE, MAX_SCALE);
    if (next <= 1.001) {
      resetZoom();
      return;
    }
    scale = next;
  }

  /* ── Жизненный цикл ────────────────────────────────────────────────────── */

  onMount(() => {
    const previous = document.body.style.overflow;
    document.body.style.overflow = 'hidden';
    closeButton?.focus();

    return () => {
      alive = false;
      document.body.style.overflow = previous;
    };
  });

  onDestroy(() => {
    alive = false;
    stopVideo();
  });

  // Пустой список (сообщение удалили или беседу закрыли) — просмотрщик уходит.
  $effect(() => {
    if (items.length > 0 || closing) return;
    closing = true;
    onclose();
  });

  // Удалили текущее сообщение — переходим на ближайшее оставшееся.
  $effect(() => {
    const list = items;
    if (list.length === 0) return;

    const found = list.findIndex((item) => item.key === currentKey);
    if (found >= 0) {
      lastIndex = found;
      return;
    }

    const target = list[Math.min(lastIndex, list.length - 1)];
    if (target) currentKey = target.key;
  });

  // Текущий кадр: полный файл; соседи — только превью (ленивая подгрузка).
  $effect(() => {
    const item = current;
    if (!item) return;

    void loadThumb(item);
    void loadFull(item);

    const previous = items[index - 1];
    const next = items[index + 1];
    if (previous) void loadThumb(previous);
    if (next) void loadThumb(next);
  });

  // Смена кадра останавливает видео: звук не продолжается в фоне.
  $effect(() => {
    void current?.key;
    return () => stopVideo();
  });
</script>

<svelte:window onkeydown={onKeydown} />

<!-- Esc и стрелки обрабатывает window-обработчик, клик по фону — мышь/тач. -->
<!-- svelte-ignore a11y_click_events_have_key_events -->
<div
  class="overlay"
  role="dialog"
  aria-modal="true"
  tabindex="-1"
  aria-label={current ? `Просмотр: ${current.attachment.name}` : 'Просмотр медиа'}
  onclick={(event) => {
    if (event.target === event.currentTarget) close();
  }}
>
  <header class="head">
    <div class="meta">
      <span class="name" title={current?.attachment.name ?? ''}>
        {current?.attachment.name ?? 'Медиа'}
      </span>
      {#if current}
        <span class="sub">
          {current.attachment.kind === 'video' ? 'Видео' : 'Фото'}
          · {formatSize(current.attachment.size)}
        </span>
      {/if}
    </div>

    <div class="actions">
      <button type="button" class="action" onclick={download}>
        <AttachmentGlyph name="download" size={16} />
        <span class="action-label">Скачать</span>
      </button>
      <button type="button" class="action" onclick={open}>
        <AttachmentGlyph name="open" size={16} />
        <span class="action-label">Открыть</span>
      </button>
      <button
        bind:this={closeButton}
        type="button"
        class="action close"
        title="Закрыть (Esc)"
        aria-label="Закрыть просмотр"
        onclick={close}
      >
        <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" aria-hidden="true">
          <path d="m6 6 12 12M18 6 6 18" />
        </svg>
      </button>
    </div>
  </header>

  {#if canPrev}
    <button
      type="button"
      class="nav prev"
      title="Предыдущее (←)"
      aria-label="Предыдущее медиа"
      onclick={(event) => {
        event.stopPropagation();
        void go(-1);
      }}
    >
      <svg width="28" height="28" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
        <path d="m15 18-6-6 6-6" />
      </svg>
    </button>
  {/if}

  {#if canNext}
    <button
      type="button"
      class="nav next"
      title="Следующее (→)"
      aria-label="Следующее медиа"
      onclick={(event) => {
        event.stopPropagation();
        void go(1);
      }}
    >
      <svg width="28" height="28" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
        <path d="m9 18 6-6-6-6" />
      </svg>
    </button>
  {/if}

  <div
    class="stage"
    class:zoomed
    class:pinching
    role="presentation"
    onpointerdown={onPointerDown}
    onpointermove={onPointerMove}
    onpointerup={onPointerUp}
    onpointercancel={onPointerCancel}
    onwheel={onWheel}
  >
    {#if current}
      {@const source = sourceOf(current)}
      {#if current.attachment.kind === 'video'}
        {#if source?.full}
          <!-- svelte-ignore a11y_media_has_caption -->
          <video
            bind:this={videoEl}
            class="media"
            src={source.full}
            controls
            playsinline
            preload="metadata"
            aria-label={current.attachment.name}
          ></video>
        {:else}
          <div class="status" role="status">
            {#if source?.failed}
              <span>Видео недоступно</span>
            {:else}
              <span class="spinner" aria-hidden="true"></span>
              <span>Загрузка видео…</span>
            {/if}
          </div>
        {/if}
      {:else}
        {#if source?.full}
          <img
            class="media"
            src={source.full}
            alt={current.attachment.name}
            style:transform={mediaTransform}
            ondblclick={toggleZoom}
          />
        {:else if source?.thumb}
          <img
            class="media preview"
            src={source.thumb}
            alt={current.attachment.name}
            style:transform={mediaTransform}
            ondblclick={toggleZoom}
          />
          <span class="spinner overlay-spinner" aria-hidden="true"></span>
        {:else}
          <div class="status" role="status">
            {#if source?.failed}
              <span>Изображение недоступно</span>
            {:else}
              <span class="spinner" aria-hidden="true"></span>
              <span>Загрузка…</span>
            {/if}
          </div>
        {/if}
      {/if}
    {/if}
  </div>

  <footer class="foot">
    <span class="counter" aria-live="polite">
      {items.length > 0 ? `${index + 1} / ${items.length}` : '0 / 0'}
    </span>
    {#if actionError}
      <span class="error" role="alert">{actionError}</span>
    {/if}
    <span class="hint">← → листать · Esc закрыть</span>
  </footer>
</div>

<style>
  .overlay {
    position: fixed;
    inset: 0;
    z-index: 90;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 0;
    background: rgba(5, 6, 8, 0.94);
    color: #f2f3f5;
    user-select: none;
  }

  .head {
    position: absolute;
    top: 0;
    right: 0;
    left: 0;
    z-index: 2;
    display: flex;
    align-items: center;
    gap: 16px;
    padding: 12px 16px;
    padding-top: max(12px, env(safe-area-inset-top));
    background: linear-gradient(to bottom, rgba(5, 6, 8, 0.82), transparent);
  }

  .meta {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
    flex: 1;
  }

  .name {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: 14px;
    font-weight: 600;
  }

  .sub {
    color: rgba(242, 243, 245, 0.62);
    font-size: 12px;
  }

  .actions {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-shrink: 0;
  }

  .action {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    height: 36px;
    padding: 0 12px;
    border: 1px solid rgba(255, 255, 255, 0.14);
    border-radius: 9px;
    background: rgba(255, 255, 255, 0.06);
    color: inherit;
    font: inherit;
    font-size: 13px;
    cursor: pointer;
  }

  .action:hover {
    background: rgba(255, 255, 255, 0.12);
  }

  .action:focus-visible,
  .nav:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }

  .action.close {
    width: 36px;
    padding: 0;
    justify-content: center;
  }

  .nav {
    position: absolute;
    top: 50%;
    z-index: 2;
    display: flex;
    align-items: center;
    justify-content: center;
    width: 48px;
    height: 48px;
    margin-top: -24px;
    border: 0;
    border-radius: 50%;
    background: rgba(16, 18, 22, 0.72);
    color: #f2f3f5;
    cursor: pointer;
  }

  .nav:hover {
    background: rgba(40, 44, 52, 0.9);
  }

  .nav.prev {
    left: 16px;
  }

  .nav.next {
    right: 16px;
  }

  .stage {
    position: relative;
    display: flex;
    align-items: center;
    justify-content: center;
    width: 100%;
    height: 100%;
    padding: 64px 88px 72px;
    overflow: hidden;
    touch-action: none;
  }

  .media {
    max-width: 100%;
    max-height: 100%;
    width: auto;
    height: auto;
    object-fit: contain;
    border-radius: 4px;
    transform-origin: center;
    transition: transform 140ms ease;
    will-change: transform;
  }

  .stage.pinching .media {
    transition: none;
  }

  .stage.zoomed .media {
    cursor: grab;
  }

  .preview {
    filter: blur(1px);
    opacity: 0.85;
  }

  .status {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 12px;
    color: rgba(242, 243, 245, 0.72);
    font-size: 13px;
  }

  .spinner {
    width: 26px;
    height: 26px;
    border: 2px solid rgba(255, 255, 255, 0.22);
    border-top-color: #f2f3f5;
    border-radius: 50%;
    animation: spin 700ms linear infinite;
  }

  .overlay-spinner {
    position: absolute;
  }

  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }

  .foot {
    position: absolute;
    right: 0;
    bottom: 0;
    left: 0;
    z-index: 2;
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 16px;
    padding: 12px 16px;
    padding-bottom: max(12px, env(safe-area-inset-bottom));
    background: linear-gradient(to top, rgba(5, 6, 8, 0.82), transparent);
    font-size: 12px;
    color: rgba(242, 243, 245, 0.7);
  }

  .counter {
    font-variant-numeric: tabular-nums;
    font-size: 13px;
    font-weight: 600;
    color: #f2f3f5;
  }

  .error {
    color: #ff9a9a;
  }

  @media (max-width: 640px) {
    .stage {
      padding: 56px 12px 64px;
    }

    .nav {
      width: 42px;
      height: 42px;
      margin-top: -21px;
    }

    .nav.prev {
      left: 6px;
    }

    .nav.next {
      right: 6px;
    }

    .action-label {
      display: none;
    }

    .action {
      width: 36px;
      padding: 0;
      justify-content: center;
    }

    .hint {
      display: none;
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .media {
      transition: none;
    }

    .spinner {
      animation-duration: 1600ms;
    }
  }
</style>
