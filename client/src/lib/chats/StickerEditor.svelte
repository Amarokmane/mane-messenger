<script lang="ts">
  import { onMount } from 'svelte';
  import Icon from '../Icon.svelte';

  let {
    file,
    onclose,
    onsave,
  }: {
    file: File;
    onclose: () => void;
    /** Готовый WebP/PNG 512×512 не больше 512 КБ. */
    onsave: (file: File) => void | Promise<void>;
  } = $props();

  const SIZE = 512;
  const LIMIT = 512 * 1024;
  const MAX_UNDO = 6;

  let canvas = $state<HTMLCanvasElement | null>(null);
  let base: HTMLCanvasElement | null = null;
  let loaded = $state(false);
  let error = $state('');
  let busy = $state(false);
  let bgMode = $state(false);
  let tolerance = $state(28);
  let zoom = $state(1);
  let offsetX = 0;
  let offsetY = 0;
  let objectUrl = '';
  let undo: ImageData[] = [];

  let drag: { x: number; y: number; ox: number; oy: number } | null = null;

  function context(target: HTMLCanvasElement): CanvasRenderingContext2D {
    const ctx = target.getContext('2d', { willReadFrequently: true });
    if (!ctx) throw new Error('canvas 2d недоступен');
    return ctx;
  }

  function render(): void {
    if (!canvas || !base) return;
    const ctx = context(canvas);
    ctx.clearRect(0, 0, SIZE, SIZE);
    ctx.imageSmoothingEnabled = true;
    ctx.imageSmoothingQuality = 'high';
    const scale = zoom;
    ctx.drawImage(
      base,
      offsetX,
      offsetY,
      SIZE * scale,
      SIZE * scale,
    );
  }

  function snapshot(): void {
    if (!base) return;
    const copy = context(base).getImageData(0, 0, SIZE, SIZE);
    undo.push(copy);
    if (undo.length > MAX_UNDO) undo.shift();
  }

  /** Зафиксировать текущий масштаб/сдвиг в базовый слой. */
  function commit(): void {
    if (!canvas || !base) return;
    if (zoom === 1 && offsetX === 0 && offsetY === 0) return;
    const work = canvas;
    const ctx = context(base);
    ctx.clearRect(0, 0, SIZE, SIZE);
    ctx.drawImage(work, 0, 0);
    zoom = 1;
    offsetX = 0;
    offsetY = 0;
    render();
  }

  function undoLast(): void {
    if (!base || undo.length === 0) return;
    const previous = undo.pop();
    if (!previous) return;
    context(base).putImageData(previous, 0, 0);
    zoom = 1;
    offsetX = 0;
    offsetY = 0;
    render();
    error = '';
  }

  function clampZoom(value: number): number {
    return Math.min(4, Math.max(0.35, value));
  }

  function setZoom(value: number): void {
    zoom = clampZoom(value);
    render();
  }

  /** Зум вокруг центра: база остаётся прежней, смещение компенсируется. */
  function zoomBy(factor: number): void {
    if (!base) return;
    const next = clampZoom(zoom * factor);
    if (next === zoom) return;
    snapshot();
    offsetX = SIZE / 2 - (SIZE / 2 - offsetX) * (next / zoom);
    offsetY = SIZE / 2 - (SIZE / 2 - offsetY) * (next / zoom);
    zoom = next;
    render();
    commit();
  }

  function onWheel(event: WheelEvent): void {
    event.preventDefault();
    if (!loaded || busy) return;
    zoomBy(event.deltaY < 0 ? 1.12 : 1 / 1.12);
  }

  function canvasPoint(event: PointerEvent): { x: number; y: number } | null {
    if (!canvas) return null;
    const rect = canvas.getBoundingClientRect();
    if (rect.width === 0 || rect.height === 0) return null;
    return {
      x: Math.floor(((event.clientX - rect.left) / rect.width) * SIZE),
      y: Math.floor(((event.clientY - rect.top) / rect.height) * SIZE),
    };
  }

  function down(event: PointerEvent): void {
    if (!loaded || busy) return;
    if (bgMode) {
      commit();
      floodAt(event);
      return;
    }

    const point = canvasPoint(event);
    if (!point) return;
    drag = { x: event.clientX, y: event.clientY, ox: offsetX, oy: offsetY };
    (event.currentTarget as HTMLElement).setPointerCapture?.(event.pointerId);
  }

  function move(event: PointerEvent): void {
    if (!drag || !canvas) return;
    const rect = canvas.getBoundingClientRect();
    if (rect.width === 0) return;
    offsetX = drag.ox + ((event.clientX - drag.x) / rect.width) * SIZE;
    offsetY = drag.oy + ((event.clientY - drag.y) / rect.height) * SIZE;
    render();
  }

  function up(event: PointerEvent): void {
    if (!drag) return;
    drag = null;
    (event.currentTarget as HTMLElement).releasePointerCapture?.(event.pointerId);
    commit();
  }

  /**
   * Flood fill от пикселя: непрозрачные соседние пиксели в пределах допуска
   * становятся прозрачными. Работает по отрисованному результату.
   */
  function floodAt(event: PointerEvent): void {
    if (!canvas) return;
    const point = canvasPoint(event);
    if (!point) return;

    const ctx = context(canvas);
    const image = ctx.getImageData(0, 0, SIZE, SIZE);
    const seed = (point.y * SIZE + point.x) * 4;
    const data = image.data;
    const alpha = data[seed + 3] ?? 0;
    if (alpha === 0) {
      error = 'Здесь уже прозрачно';
      return;
    }

    snapshot();
    fillFrom(image, [seed], tolerance);
    ctx.putImageData(image, 0, 0);
    commit();
    error = '';
  }

  /** Удаление фона от всех краёв: каждая граничная точка — свой источник. */
  function removeEdges(): void {
    if (!canvas) return;
    const ctx = context(canvas);
    const image = ctx.getImageData(0, 0, SIZE, SIZE);
    const seeds: number[] = [];

    for (let x = 0; x < SIZE; x += 1) {
      seeds.push((0 * SIZE + x) * 4, ((SIZE - 1) * SIZE + x) * 4);
    }
    for (let y = 0; y < SIZE; y += 1) {
      seeds.push((y * SIZE + 0) * 4, (y * SIZE + (SIZE - 1)) * 4);
    }

    snapshot();
    fillFrom(image, seeds, tolerance);
    ctx.putImageData(image, 0, 0);
    commit();
    error = '';
  }

  function fillFrom(image: ImageData, seeds: number[], tolerancePercent: number): void {
    const data = image.data;
    const threshold = (tolerancePercent / 100) * 255;
    const limit = threshold * threshold * 3;
    const queue = new Int32Array(SIZE * SIZE);
    const visited = new Uint8Array(SIZE * SIZE);
    let head = 0;
    let tail = 0;

    for (const seed of seeds) {
      const pixel = seed / 4;
      if (!visited[pixel]) {
        visited[pixel] = 1;
        queue[tail++] = pixel;
      }
    }

    while (head < tail) {
      const pixel = queue[head++];
      const offset = pixel * 4;
      const a = data[offset + 3] ?? 0;
      if (a === 0) continue;

      // Источник берётся у первого непрозрачного соседа: для каждого
      // пикселя сравниваем с цветом, от которого пришли.
      const x = pixel % SIZE;
      const y = (pixel - x) / SIZE;
      let comparable = false;
      let r = 0;
      let g = 0;
      let b = 0;

      for (let index = 0; index < 4; index += 1) {
        const nx = x + (index === 0 ? 1 : index === 1 ? -1 : 0);
        const ny = y + (index === 2 ? 1 : index === 3 ? -1 : 0);
        if (nx < 0 || ny < 0 || nx >= SIZE || ny >= SIZE) continue;
        const neighbour = (ny * SIZE + nx) * 4;
        const na = data[neighbour + 3] ?? 0;
        if (na === 0) continue;
        r = data[neighbour] ?? 0;
        g = data[neighbour + 1] ?? 0;
        b = data[neighbour + 2] ?? 0;
        comparable = true;
        break;
      }

      if (!comparable) continue;

      const dr = (data[offset] ?? 0) - r;
      const dg = (data[offset + 1] ?? 0) - g;
      const db = (data[offset + 2] ?? 0) - b;
      if (dr * dr + dg * dg + db * db > limit) continue;

      data[offset + 3] = 0;

      const neighbours = [
        y > 0 ? pixel - SIZE : -1,
        y < SIZE - 1 ? pixel + SIZE : -1,
        x > 0 ? pixel - 1 : -1,
        x < SIZE - 1 ? pixel + 1 : -1,
      ];
      for (const next of neighbours) {
        if (next >= 0 && !visited[next]) {
          visited[next] = 1;
          queue[tail++] = next;
        }
      }
    }
  }

  /** Обрезать прозрачные края: содержимое растягивается на весь квадрат. */
  function trimEdges(): void {
    if (!base) return;
    const ctx = context(base);
    const image = ctx.getImageData(0, 0, SIZE, SIZE);
    const data = image.data;
    let minX = SIZE;
    let minY = SIZE;
    let maxX = -1;
    let maxY = -1;

    for (let y = 0; y < SIZE; y += 1) {
      for (let x = 0; x < SIZE; x += 1) {
        if ((data[(y * SIZE + x) * 4 + 3] ?? 0) > 4) {
          if (x < minX) minX = x;
          if (x > maxX) maxX = x;
          if (y < minY) minY = y;
          if (y > maxY) maxY = y;
        }
      }
    }

    if (maxX < minX || maxY < minY) {
      error = 'Нет видимого изображения';
      return;
    }

    const width = maxX - minX + 1;
    const height = maxY - minY + 1;
    if (width === SIZE && height === SIZE) {
      error = 'Прозрачных краёв нет';
      return;
    }

    snapshot();
    const next = document.createElement('canvas');
    next.width = SIZE;
    next.height = SIZE;
    const nextCtx = context(next);
    const scale = SIZE / Math.max(width, height);
    const dx = (SIZE - width * scale) / 2;
    const dy = (SIZE - height * scale) / 2;
    nextCtx.drawImage(base, minX, minY, width, height, dx, dy, width * scale, height * scale);
    base = next;
    zoom = 1;
    offsetX = 0;
    offsetY = 0;
    render();
    error = '';
  }

  function toBlob(target: HTMLCanvasElement, type: string, quality?: number): Promise<Blob | null> {
    return new Promise((resolve) => target.toBlob(resolve, type, quality));
  }

  async function save(): Promise<void> {
    if (!base || busy) return;
    commit();
    busy = true;
    error = '';

    try {
      let blob: Blob | null = null;

      for (const quality of [0.92, 0.8, 0.65, 0.5]) {
        blob = await toBlob(base, 'image/webp', quality);
        if (blob && blob.size <= LIMIT) break;
      }

      if (!blob || blob.size > LIMIT) {
        const png = await toBlob(base, 'image/png');
        if (png && png.size <= LIMIT) blob = png;
      }

      if (!blob || blob.size > LIMIT) {
        error = 'Не удалось уложиться в 512 КБ. Упростите изображение.';
        return;
      }

      const extension = blob.type === 'image/png' ? 'png' : 'webp';
      await onsave(
        new File([blob], `sticker.${extension}`, {
          type: blob.type || 'image/webp',
          lastModified: Date.now(),
        }),
      );
    } catch {
      error = 'Не удалось сохранить стикер';
    } finally {
      busy = false;
    }
  }

  onMount(() => {
    const image = new Image();
    objectUrl = URL.createObjectURL(file);

    image.onload = () => {
      const next = document.createElement('canvas');
      next.width = SIZE;
      next.height = SIZE;
      const ctx = context(next);
      const scale = Math.min(SIZE / image.naturalWidth, SIZE / image.naturalHeight);
      const width = image.naturalWidth * scale;
      const height = image.naturalHeight * scale;
      ctx.drawImage(image, (SIZE - width) / 2, (SIZE - height) / 2, width, height);
      base = next;
      loaded = true;
      render();
    };

    image.onerror = () => {
      error = 'Не удалось открыть изображение';
    };

    image.src = objectUrl;

    return () => {
      if (objectUrl) URL.revokeObjectURL(objectUrl);
    };
  });
</script>

<div class="backdrop" role="presentation">
  <div class="dialog" role="dialog" aria-modal="true" aria-label="Редактор стикера">
    <header>
      <div>
        <h2>Новый стикер</h2>
        <p class="hint">
          Перетаскивайте изображение, масштаб — колесом. Сначала кадрируйте, потом
          убирайте фон.
        </p>
      </div>
      <button type="button" class="icon" aria-label="Закрыть" onclick={onclose}>
        <Icon name="close" size={18} />
      </button>
    </header>

    <div class="stage">
      <canvas
        bind:this={canvas}
        width={SIZE}
        height={SIZE}
        class:picking={bgMode}
        onpointerdown={down}
        onpointermove={move}
        onpointerup={up}
        onpointercancel={up}
        onwheel={onWheel}
      ></canvas>
      {#if !loaded}
        <span class="status">Загрузка…</span>
      {/if}
    </div>

    <div class="tools">
      <label class="zoom">
        <span>Масштаб</span>
        <input
          type="range"
          min="35"
          max="400"
          value={Math.round(zoom * 100)}
          oninput={(event) => setZoom(Number(event.currentTarget.value) / 100)}
          onchange={commit}
        />
      </label>

      <div class="row">
        <button
          type="button"
          class="tool"
          class:active={bgMode}
          title="Клик по фону удаляет связную область"
          onclick={() => (bgMode = !bgMode)}
        >
          Убрать фон
        </button>
        <button
          type="button"
          class="tool"
          title="Удалить фон, начиная от всех краёв"
          onclick={removeEdges}
          disabled={!loaded || busy}
        >
          По краям
        </button>
        <button type="button" class="tool" onclick={undoLast} disabled={undo.length === 0}>
          Отменить
        </button>
        <button type="button" class="tool" onclick={trimEdges} disabled={!loaded || busy}>
          Обрезать края
        </button>
      </div>

      {#if bgMode}
        <label class="zoom">
          <span>Допуск</span>
          <input type="range" min="0" max="100" bind:value={tolerance} />
          <span class="value">{tolerance}%</span>
        </label>
      {/if}

      {#if error}
        <p class="error">{error}</p>
      {/if}
    </div>

    <footer>
      <button type="button" class="secondary" onclick={onclose}>Отмена</button>
      <button type="button" class="primary" onclick={save} disabled={!loaded || busy}>
        {busy ? 'Сохраняем…' : 'Сохранить стикер'}
      </button>
    </footer>
  </div>
</div>

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    z-index: 120;
    display: grid;
    place-items: center;
    padding: 16px;
    background: color-mix(in srgb, #000 55%, transparent);
  }

  .dialog {
    display: flex;
    flex-direction: column;
    gap: 14px;
    width: min(560px, 100%);
    max-height: min(92vh, 860px);
    padding: 16px;
    overflow: auto;
    border: 1px solid var(--border);
    border-radius: 16px;
    background: var(--surface);
    box-shadow: 0 24px 60px rgb(0 0 0 / 35%);
  }

  header {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 12px;
  }

  h2 {
    margin: 0 0 4px;
    font-size: 16px;
    font-weight: 650;
    line-height: 1.2;
  }

  .hint {
    margin: 0;
    color: var(--muted);
    font-size: 12px;
    line-height: 1.4;
  }

  .icon {
    display: inline-flex;
    flex: none;
    align-items: center;
    justify-content: center;
    width: 30px;
    height: 30px;
    border: 0;
    border-radius: 8px;
    background: none;
    color: var(--muted);
    cursor: pointer;
  }

  .icon:hover {
    background: color-mix(in srgb, var(--text) 7%, transparent);
    color: var(--text);
  }

  .stage {
    position: relative;
    display: grid;
    place-items: center;
    overflow: hidden;
    border: 1px solid var(--border);
    border-radius: 12px;
    background-color: #e9e9e9;
    background-image:
      linear-gradient(45deg, #cfcfcf 25%, transparent 25%),
      linear-gradient(-45deg, #cfcfcf 25%, transparent 25%),
      linear-gradient(45deg, transparent 75%, #cfcfcf 75%),
      linear-gradient(-45deg, transparent 75%, #cfcfcf 75%);
    background-size: 20px 20px;
    background-position: 0 0, 0 10px, 10px -10px, -10px 0;
  }

  canvas {
    display: block;
    width: 100%;
    max-width: 512px;
    height: auto;
    aspect-ratio: 1;
    cursor: grab;
    touch-action: none;
  }

  canvas:active {
    cursor: grabbing;
  }

  canvas.picking {
    cursor: crosshair;
  }

  .status {
    position: absolute;
    color: var(--muted);
    font-size: 12px;
  }

  .tools {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .zoom {
    display: flex;
    align-items: center;
    gap: 10px;
    color: var(--muted);
    font-size: 12px;
  }

  .zoom input[type='range'] {
    flex: 1;
    accent-color: var(--accent);
  }

  .value {
    min-width: 38px;
    text-align: right;
    font-variant-numeric: tabular-nums;
  }

  .row {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }

  .tool {
    padding: 6px 10px;
    border: 1px solid var(--border);
    border-radius: 8px;
    background: var(--surface-2);
    color: var(--text);
    font-size: 12px;
    cursor: pointer;
  }

  .tool:hover:not(:disabled) {
    border-color: color-mix(in srgb, var(--accent) 45%, var(--border));
  }

  .tool.active {
    border-color: var(--accent);
    background: color-mix(in srgb, var(--accent) 14%, var(--surface));
  }

  .tool:disabled {
    opacity: 0.5;
    cursor: default;
  }

  .error {
    margin: 0;
    color: var(--danger);
    font-size: 12px;
  }

  footer {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }

  footer button {
    padding: 8px 14px;
    border-radius: 9px;
    font-size: 13px;
    font-weight: 550;
    cursor: pointer;
  }

  .secondary {
    border: 1px solid var(--border);
    background: none;
    color: var(--text);
  }

  .primary {
    border: 1px solid var(--accent);
    background: var(--accent);
    color: var(--accent-text);
  }

  .primary:disabled {
    opacity: 0.6;
    cursor: default;
  }
</style>
