<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import Icon from '../Icon.svelte';
  import { formatSize } from './attachments';

  let {
    file,
    onchoose,
    onclose,
  }: {
    file: File;
    /** Выбранный файл: сжатый или исходный. */
    onchoose: (file: File) => void;
    onclose: () => void;
  } = $props();

  /** M22: длинная сторона и качество сжатия. */
  const MAX_SIDE = 1600;
  const QUALITY = 0.82;
  const STORE_KEY = 'mane.image.send.mode';

  type Mode = 'compress' | 'original';

  interface Compressed {
    file: File;
    width: number;
    height: number;
  }

  function rememberedMode(): Mode {
    try {
      return localStorage.getItem(STORE_KEY) === 'original' ? 'original' : 'compress';
    } catch {
      return 'compress';
    }
  }

  let mode = $state<Mode>(rememberedMode());
  let preparing = $state(true);
  let error = $state('');
  let originalSize = $state(0);
  let originalWidth = $state(0);
  let originalHeight = $state(0);
  let compressed = $state<Compressed | null>(null);
  let preview = $state('');

  function loadImage(source: File): Promise<HTMLImageElement> {
    return new Promise((resolve, reject) => {
      const url = URL.createObjectURL(source);
      const image = new Image();
      image.onload = () => {
        URL.revokeObjectURL(url);
        resolve(image);
      };
      image.onerror = () => {
        URL.revokeObjectURL(url);
        reject(new Error('decode'));
      };
      image.src = url;
    });
  }

  function toBlob(canvas: HTMLCanvasElement, type: string): Promise<Blob | null> {
    return new Promise((resolve) => canvas.toBlob(resolve, type, QUALITY));
  }

  async function prepare(): Promise<void> {
    originalSize = file.size;
    preview = URL.createObjectURL(file);

    let image: HTMLImageElement;
    try {
      image = await loadImage(file);
    } catch {
      preparing = false;
      error = 'Не удалось прочитать изображение';
      mode = 'original';
      return;
    }

    originalWidth = image.naturalWidth;
    originalHeight = image.naturalHeight;

    const scale = Math.min(1, MAX_SIDE / Math.max(originalWidth, originalHeight));
    const width = Math.max(1, Math.round(originalWidth * scale));
    const height = Math.max(1, Math.round(originalHeight * scale));

    try {
      const canvas = document.createElement('canvas');
      canvas.width = width;
      canvas.height = height;
      const context = canvas.getContext('2d');
      if (!context) throw new Error('canvas');
      context.imageSmoothingEnabled = true;
      context.imageSmoothingQuality = 'high';
      context.drawImage(image, 0, 0, width, height);

      // WebP сохраняет прозрачность; JPEG — запасной путь для старых WebView2.
      let blob = await toBlob(canvas, 'image/webp');
      let mime = blob?.type ?? '';

      if (!blob || mime !== 'image/webp') {
        context.fillStyle = '#ffffff';
        context.fillRect(0, 0, width, height);
        context.drawImage(image, 0, 0, width, height);
        blob = await toBlob(canvas, 'image/jpeg');
        mime = blob?.type ?? '';
      }

      if (!blob) throw new Error('encode');

      const base = file.name.replace(/\.[^.]+$/, '') || 'photo';
      const extension = mime === 'image/webp' ? 'webp' : 'jpg';
      const name = `${base}.${extension}`;

      compressed = {
        file: new File([blob], name, { type: mime || 'image/jpeg', lastModified: Date.now() }),
        width,
        height,
      };
    } catch {
      error = 'Не удалось сжать — можно отправить оригинал';
      mode = 'original';
    } finally {
      preparing = false;
    }
  }

  const saving = $derived(
    compressed && originalSize > 0
      ? Math.round((1 - compressed.file.size / originalSize) * 100)
      : 0,
  );

  function choose(next: Mode): void {
    if (next === 'compress' && !compressed) return;
    mode = next;
    try {
      localStorage.setItem(STORE_KEY, next);
    } catch {
      // Приватный режим: выбор действует только в этой сессии.
    }
  }

  function confirm(): void {
    if (preparing) return;
    const chosen = mode === 'original' ? file : compressed?.file;
    if (!chosen) return;
    onchoose(chosen);
  }

  function onKey(event: KeyboardEvent): void {
    if (event.key !== 'Escape') return;
    event.preventDefault();
    event.stopPropagation();
    onclose();
  }

  onMount(() => {
    void prepare();
  });

  onDestroy(() => {
    if (preview) URL.revokeObjectURL(preview);
  });
</script>

<svelte:window onkeydown={onKey} />

<div class="overlay" role="dialog" aria-modal="true" aria-label="Отправка изображения">
  <button type="button" class="backdrop" aria-label="Закрыть" onclick={onclose}></button>

  <div class="panel">
    <header class="head">
      <div>
        <h2>Отправить фото</h2>
        <p class="sub">
          {file.name} · {originalWidth > 0 ? `${originalWidth}×${originalHeight}` : '…'}
        </p>
      </div>
      <button type="button" class="icon" aria-label="Закрыть" onclick={onclose}>
        <Icon name="close" size={18} />
      </button>
    </header>

    <div class="preview">
      {#if preview}
        <img src={preview} alt="" />
      {/if}
      {#if preparing}
        <span class="preparing" role="status">Считаем размер…</span>
      {/if}
    </div>

    <div class="options" role="radiogroup" aria-label="Качество отправки">
      <button
        type="button"
        class="option"
        class:active={mode === 'compress'}
        role="radio"
        aria-checked={mode === 'compress'}
        disabled={!compressed || preparing}
        onclick={() => choose('compress')}
      >
        <span class="radio" aria-hidden="true"></span>
        <span class="copy">
          <span class="title">Сжать</span>
          <span class="detail">
            {#if compressed}
              до {MAX_SIDE} px · {compressed.width}×{compressed.height}
            {:else if preparing}
              готовим…
            {:else}
              недоступно
            {/if}
          </span>
        </span>
        <span class="sizes">
          {#if compressed}
            <span class="after">{formatSize(compressed.file.size)}</span>
            <span class="before">{formatSize(originalSize)}</span>
            {#if saving > 0}
              <span class="save">−{saving}%</span>
            {:else}
              <span class="save flat">без выигрыша</span>
            {/if}
          {:else}
            <span class="before">{formatSize(originalSize)}</span>
          {/if}
        </span>
      </button>

      <button
        type="button"
        class="option"
        class:active={mode === 'original'}
        role="radio"
        aria-checked={mode === 'original'}
        disabled={preparing}
        onclick={() => choose('original')}
      >
        <span class="radio" aria-hidden="true"></span>
        <span class="copy">
          <span class="title">Оригинал</span>
          <span class="detail">без перекодирования · {originalWidth}×{originalHeight}</span>
        </span>
        <span class="sizes">
          <span class="after">{formatSize(originalSize)}</span>
        </span>
      </button>
    </div>

    {#if error}
      <p class="error" role="status">{error}</p>
    {/if}

    <footer class="foot">
      <button type="button" class="cancel" onclick={onclose}>Отмена</button>
      <button
        type="button"
        class="submit"
        disabled={preparing || (mode === 'compress' && !compressed)}
        onclick={confirm}
      >
        Отправить
      </button>
    </footer>
  </div>
</div>

<style>
  .overlay {
    position: fixed;
    inset: 0;
    z-index: 62;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 20px;
    background: color-mix(in srgb, var(--bg) 78%, transparent);
  }

  .backdrop {
    position: absolute;
    inset: 0;
    border: 0;
    background: transparent;
    cursor: default;
  }

  .panel {
    position: relative;
    width: min(100%, 420px);
    padding: 16px;
    border: 1px solid var(--border);
    border-radius: var(--radius-panel);
    background: var(--surface);
    box-shadow: var(--shadow-float);
  }

  .head {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 12px;
  }

  h2 {
    margin: 0;
    color: var(--text);
    font-size: 15px;
    font-weight: 600;
    line-height: 20px;
  }

  .sub {
    margin: 2px 0 0;
    color: var(--muted);
    font-size: 11.5px;
    line-height: 16px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .icon {
    flex: none;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 30px;
    height: 30px;
    border: 0;
    border-radius: 8px;
    background: transparent;
    color: var(--muted);
    cursor: pointer;
  }

  .icon:hover {
    background: var(--surface-2);
    color: var(--text);
  }

  .preview {
    position: relative;
    display: flex;
    align-items: center;
    justify-content: center;
    height: 150px;
    margin: 12px 0;
    border-radius: 10px;
    background: var(--surface-2);
    overflow: hidden;
  }

  .preview img {
    max-width: 100%;
    max-height: 100%;
    object-fit: contain;
  }

  .preparing {
    position: absolute;
    inset: auto 8px 8px;
    padding: 3px 8px;
    border-radius: 6px;
    background: color-mix(in srgb, var(--bg) 82%, transparent);
    color: var(--muted);
    font-size: 11px;
    text-align: center;
  }

  .options {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .option {
    display: flex;
    align-items: center;
    gap: 10px;
    width: 100%;
    padding: 9px 10px;
    border: 1px solid color-mix(in srgb, var(--border) 80%, transparent);
    border-radius: 10px;
    background: transparent;
    color: var(--text);
    font: inherit;
    text-align: left;
    cursor: pointer;
    transition: border-color var(--t) var(--ease), background var(--t) var(--ease);
  }

  .option:hover:not(:disabled) {
    background: var(--surface-2);
  }

  .option.active {
    border-color: var(--accent);
    background: color-mix(in srgb, var(--accent) 7%, transparent);
  }

  .option:disabled {
    opacity: 0.55;
    cursor: default;
  }

  .radio {
    flex: none;
    width: 15px;
    height: 15px;
    border: 1.5px solid color-mix(in srgb, var(--muted) 65%, transparent);
    border-radius: 50%;
  }

  .option.active .radio {
    border-color: var(--accent);
    box-shadow: inset 0 0 0 3px var(--accent);
  }

  .copy {
    display: flex;
    flex-direction: column;
    min-width: 0;
    flex: 1;
  }

  .title {
    font-size: 13px;
    font-weight: 600;
    line-height: 17px;
  }

  .detail {
    color: var(--muted);
    font-size: 11px;
    line-height: 15px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .sizes {
    display: flex;
    flex-direction: column;
    align-items: flex-end;
    gap: 1px;
    flex: none;
  }

  .after {
    color: var(--text);
    font-size: 12px;
    font-weight: 600;
  }

  .before {
    color: var(--muted);
    font-size: 10.5px;
    text-decoration: line-through;
  }

  .save {
    color: var(--accent);
    font-size: 10.5px;
    font-weight: 600;
  }

  .save.flat {
    color: var(--muted);
    font-weight: 500;
  }

  .error {
    margin: 8px 0 0;
    color: var(--danger);
    font-size: 11.5px;
    line-height: 16px;
  }

  .foot {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    margin-top: 14px;
  }

  .cancel,
  .submit {
    height: 34px;
    padding: 0 14px;
    border-radius: 9px;
    font: inherit;
    font-size: 12.5px;
    font-weight: 500;
    cursor: pointer;
  }

  .cancel {
    border: 1px solid var(--border);
    background: transparent;
    color: var(--muted);
  }

  .cancel:hover {
    background: var(--surface-2);
    color: var(--text);
  }

  .submit {
    border: 0;
    background: var(--accent);
    color: var(--accent-text);
  }

  .submit:hover:not(:disabled) {
    background: color-mix(in srgb, var(--accent) 86%, var(--text));
  }

  .submit:disabled {
    opacity: 0.6;
    cursor: default;
  }
</style>
