<script lang="ts">
  import { onMount } from 'svelte';
  import type { AppearanceColors } from '../api-types';
  import { appearance } from '../appearance.svelte';
  import { loadSystemFonts } from './local-fonts';
  import { FALLBACK_FONTS, THEME_PRESETS } from './presets';

  type EditableColor = 'bg' | 'surface' | 'text' | 'accent';

  const colorFields: { key: EditableColor; label: string }[] = [
    { key: 'bg', label: 'Фон' },
    { key: 'surface', label: 'Панель' },
    { key: 'text', label: 'Текст' },
    { key: 'accent', label: 'Акцент' },
  ];

  const fits: { id: 'cover' | 'contain' | 'tile'; label: string }[] = [
    { id: 'cover', label: 'Заполнить' },
    { id: 'contain', label: 'Вписать' },
    { id: 'tile', label: 'Плитка' },
  ];

  const colors = $derived(appearance.colors);
  const background = $derived(appearance.background);
  const fontOptions = $derived.by(() => {
    const current = appearance.font.family;
    const list = [...fonts];
    if (current && !list.includes(current)) list.unshift(current);
    return list;
  });

  let fonts = $state<string[]>([...FALLBACK_FONTS]);
  let fontsLoading = $state(false);
  let fontsNote = $state<string | null>(null);
  let customError = $state<string | null>(null);
  let uploading = $state(false);
  let fileInput = $state<HTMLInputElement | null>(null);

  onMount(() => {
    void appearance.loadPresets();
  });

  function isActivePreset(preset: AppearanceColors): boolean {
    return (
      preset.bg.toLowerCase() === colors.bg.toLowerCase() &&
      preset.surface.toLowerCase() === colors.surface.toLowerCase() &&
      preset.accent.toLowerCase() === colors.accent.toLowerCase()
    );
  }

  function onColorInput(key: EditableColor, event: Event): void {
    appearance.setColor(key, (event.currentTarget as HTMLInputElement).value);
  }

  function onRange(key: 'blur' | 'dim' | 'opacity', event: Event): void {
    appearance.setBackgroundOption(key, Number((event.currentTarget as HTMLInputElement).value));
  }

  function onFontChange(event: Event): void {
    const value = (event.currentTarget as HTMLSelectElement).value;
    appearance.setFontFamily(value ? value : null);
  }

  async function loadFonts(): Promise<void> {
    fontsLoading = true;
    fontsNote = null;
    try {
      const result = await loadSystemFonts();
      fonts = result.fonts;
      fontsNote = result.fromSystem
        ? `Загружено шрифтов: ${result.fonts.length}`
        : result.error ?? 'Системный список недоступен — стандартные шрифты';
    } finally {
      fontsLoading = false;
    }
  }

  function pickCustom(): void {
    customError = null;
    fileInput?.click();
  }

  async function onFile(event: Event): Promise<void> {
    const input = event.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    input.value = '';
    if (!file) return;

    uploading = true;
    customError = null;
    try {
      await appearance.uploadCustomBackground(file);
    } catch (error) {
      customError = error instanceof Error ? error.message : String(error);
    } finally {
      uploading = false;
    }
  }

  async function removeCustom(): Promise<void> {
    customError = null;
    await appearance.clearCustomBackground();
  }
</script>

<div class="appearance">
  <div class="group">
    <h3>Тема</h3>
    <div class="presets" role="group" aria-label="Пресет темы">
      {#each THEME_PRESETS as preset (preset.id)}
        <button
          type="button"
          class="preset"
          class:active={isActivePreset(preset.colors)}
          aria-pressed={isActivePreset(preset.colors)}
          onclick={() => appearance.applyThemePreset(preset.id)}
        >
          <span class="swatch" style:background={preset.colors.bg}>
            <span class="swatch-panel" style:background={preset.colors.surface}></span>
            <span class="swatch-accent" style:background={preset.colors.accent}></span>
          </span>
          <span class="preset-name">{preset.name}</span>
        </button>
      {/each}
    </div>
  </div>

  <div class="group">
    <div class="group-head">
      <h3>Цвета</h3>
      <button type="button" class="ghost" onclick={() => appearance.resetColors()}>
        Сбросить
      </button>
    </div>
    <div class="colors">
      {#each colorFields as field (field.key)}
        <label class="color-row">
          <span class="label">{field.label}</span>
          <span class="color-control">
            <input
              type="color"
              value={colors[field.key]}
              aria-label={field.label}
              oninput={(event) => onColorInput(field.key, event)}
            />
            <code>{colors[field.key]}</code>
          </span>
        </label>
      {/each}
    </div>
  </div>

  <div class="group">
    <h3>Фон</h3>
    <div class="bg-grid">
      {#each appearance.presets as preset (preset.id)}
        <button
          type="button"
          class="bg-card"
          class:active={background.kind === 'preset' && background.presetId === preset.id}
          aria-pressed={background.kind === 'preset' && background.presetId === preset.id}
          onclick={() => appearance.selectBackgroundPreset(preset.id)}
        >
          <span
            class="bg-thumb"
            style:background-image={appearance.presetUrls[preset.id]
              ? `url("${appearance.presetUrls[preset.id]}")`
              : undefined}
          ></span>
          <span class="bg-name">{preset.name}</span>
        </button>
      {/each}

      {#if background.kind === 'custom' && appearance.backgroundUrl}
        <div class="bg-card active static">
          <span
            class="bg-thumb"
            style:background-image={`url("${appearance.backgroundUrl}")`}
          ></span>
          <span class="bg-name">Свой</span>
        </div>
      {/if}
    </div>

    <div class="actions">
      <button type="button" class="action" disabled={uploading} onclick={pickCustom}>
        {uploading ? 'Загружаем…' : 'Свой фон'}
      </button>
      {#if background.kind === 'custom'}
        <button type="button" class="action" onclick={() => void removeCustom()}>Убрать</button>
      {/if}
      <button
        type="button"
        class="action"
        class:active={background.kind === 'none'}
        onclick={() => appearance.setBackgroundKind('none')}
      >
        Без фона
      </button>
    </div>
    <input
      bind:this={fileInput}
      type="file"
      accept="image/*"
      hidden
      onchange={(event) => void onFile(event)}
    />
    {#if customError}
      <p class="hint error">{customError}</p>
    {/if}

    {#if background.kind !== 'none'}
      <label class="slider-row">
        <span class="label">Размытие <output>{background.blur}px</output></span>
        <input
          type="range"
          min="0"
          max="40"
          step="1"
          value={background.blur}
          oninput={(event) => onRange('blur', event)}
        />
      </label>
      <label class="slider-row">
        <span class="label">Затемнение <output>{background.dim}%</output></span>
        <input
          type="range"
          min="0"
          max="100"
          step="1"
          value={background.dim}
          oninput={(event) => onRange('dim', event)}
        />
      </label>
      <label class="slider-row">
        <span class="label">Прозрачность <output>{background.opacity}%</output></span>
        <input
          type="range"
          min="0"
          max="100"
          step="1"
          value={background.opacity}
          oninput={(event) => onRange('opacity', event)}
        />
      </label>

      <div class="row">
        <span class="label">Заполнение</span>
        <div class="segmented" role="group" aria-label="Заполнение фона">
          {#each fits as fit (fit.id)}
            <button
              type="button"
              class="segment"
              class:active={background.fit === fit.id}
              aria-pressed={background.fit === fit.id}
              onclick={() => appearance.setBackgroundFit(fit.id)}
            >
              {fit.label}
            </button>
          {/each}
        </div>
      </div>
    {/if}
  </div>

  <div class="group">
    <h3>Шрифт</h3>
    <div class="row">
      <select class="select" value={appearance.font.family ?? ''} onchange={onFontChange}>
        <option value="">По умолчанию</option>
        {#each fontOptions as family (family)}
          <option value={family}>{family}</option>
        {/each}
      </select>
      <button type="button" class="action" disabled={fontsLoading} onclick={() => void loadFonts()}>
        {fontsLoading ? 'Загружаем…' : 'Загрузить шрифты системы'}
      </button>
    </div>
    {#if fontsNote}
      <p class="hint">{fontsNote}</p>
    {/if}

    <label class="slider-row">
      <span class="label">Размер <output>{appearance.font.size}px</output></span>
      <input
        type="range"
        min="12"
        max="20"
        step="1"
        value={appearance.font.size}
        oninput={(event) =>
          appearance.setFontSize(Number((event.currentTarget as HTMLInputElement).value))}
      />
    </label>
  </div>

  <div class="group">
    <h3>Форма</h3>
    <label class="slider-row">
      <span class="label">Радиус <output>{appearance.current.radius}px</output></span>
      <input
        type="range"
        min="0"
        max="24"
        step="1"
        value={appearance.current.radius}
        oninput={(event) =>
          appearance.setRadius(Number((event.currentTarget as HTMLInputElement).value))}
      />
    </label>

    <div class="row">
      <span class="label">Плотность</span>
      <div class="segmented" role="group" aria-label="Плотность интерфейса">
        <button
          type="button"
          class="segment"
          class:active={appearance.current.density === 'cozy'}
          aria-pressed={appearance.current.density === 'cozy'}
          onclick={() => appearance.setDensity('cozy')}
        >
          Обычная
        </button>
        <button
          type="button"
          class="segment"
          class:active={appearance.current.density === 'compact'}
          aria-pressed={appearance.current.density === 'compact'}
          onclick={() => appearance.setDensity('compact')}
        >
          Плотная
        </button>
      </div>
    </div>
  </div>

  <p class="hint">Изменения применяются сразу и сохраняются автоматически.</p>
</div>

<style>
  .appearance {
    display: flex;
    flex-direction: column;
    gap: 18px;
  }

  .group {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .group + .group {
    padding-top: 16px;
    border-top: 1px solid var(--border);
  }

  h3 {
    margin: 0;
    color: var(--muted);
    font-size: 11px;
    font-weight: 600;
    letter-spacing: 0.04em;
    text-transform: uppercase;
  }

  .group-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
  }

  .presets {
    display: grid;
    grid-template-columns: repeat(4, minmax(0, 1fr));
    gap: 8px;
  }

  .preset {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 6px;
    border: 1px solid color-mix(in srgb, var(--border) 80%, var(--surface));
    border-radius: var(--radius-card);
    background: var(--surface);
    color: var(--text);
    text-align: left;
    transition:
      border-color var(--t) var(--ease),
      background-color var(--t) var(--ease);
  }

  @media (hover: hover) {
    .preset:hover {
      background: color-mix(in srgb, var(--text) 5%, var(--surface));
    }
  }

  .preset.active {
    border-color: var(--accent);
  }

  .swatch {
    position: relative;
    display: block;
    height: 44px;
    border: 1px solid var(--border);
    border-radius: calc(var(--radius) * 0.6);
    overflow: hidden;
  }

  .swatch-panel {
    position: absolute;
    left: 8px;
    top: 8px;
    width: 58%;
    height: 22px;
    border-radius: 3px;
  }

  .swatch-accent {
    position: absolute;
    right: 8px;
    bottom: 8px;
    width: 16px;
    height: 16px;
    border-radius: 50%;
  }

  .preset-name {
    font-size: 12px;
    line-height: 1.3;
  }

  .colors {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 8px 16px;
  }

  .color-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    min-height: 36px;
  }

  .color-control {
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .color-control code {
    color: var(--muted);
    font-family: var(--mono);
    font-size: 11px;
  }

  input[type='color'] {
    width: 34px;
    height: 26px;
    padding: 0;
    border: 1px solid var(--border);
    border-radius: 6px;
    background: var(--surface);
    cursor: pointer;
  }

  input[type='color']::-webkit-color-swatch-wrapper {
    padding: 2px;
  }

  input[type='color']::-webkit-color-swatch {
    border: 0;
    border-radius: 4px;
  }

  .bg-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(104px, 1fr));
    gap: 8px;
  }

  .bg-card {
    display: flex;
    flex-direction: column;
    gap: 5px;
    padding: 5px;
    border: 1px solid color-mix(in srgb, var(--border) 80%, var(--surface));
    border-radius: var(--radius-card);
    background: var(--surface);
    color: var(--text);
    text-align: left;
    transition:
      border-color var(--t) var(--ease),
      background-color var(--t) var(--ease);
  }

  @media (hover: hover) {
    .bg-card:hover {
      background: color-mix(in srgb, var(--text) 5%, var(--surface));
    }
  }

  .bg-card.active {
    border-color: var(--accent);
  }

  .bg-card.static {
    cursor: default;
  }

  .bg-thumb {
    display: block;
    height: 58px;
    border-radius: calc(var(--radius) * 0.6);
    background-color: var(--surface-2);
    background-position: center;
    background-size: cover;
  }

  .bg-name {
    font-size: 11px;
    color: var(--muted);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }

  .action,
  .ghost {
    min-height: 34px;
    padding: 0 12px;
    border: 1px solid color-mix(in srgb, var(--border) 82%, var(--surface));
    border-radius: 9px;
    background: var(--surface-2);
    color: var(--text);
    font-size: 12px;
    transition:
      border-color var(--t) var(--ease),
      background-color var(--t) var(--ease);
  }

  @media (hover: hover) {
    .action:hover,
    .ghost:hover {
      border-color: color-mix(in srgb, var(--accent) 40%, var(--border));
    }
  }

  .action.active {
    border-color: color-mix(in srgb, var(--accent) 55%, var(--border));
    background: color-mix(in srgb, var(--accent) 13%, var(--surface));
    color: var(--text);
  }

  .action:disabled {
    opacity: 0.6;
  }

  .ghost {
    min-height: 26px;
    padding: 0 10px;
    background: transparent;
  }

  .row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    flex-wrap: wrap;
  }

  .label {
    color: var(--text);
    font-size: 13px;
  }

  .slider-row {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .slider-row .label {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    color: var(--muted);
    font-size: 12px;
  }

  output {
    color: var(--text);
    font-family: var(--mono);
    font-size: 11px;
  }

  input[type='range'] {
    width: 100%;
    accent-color: var(--accent);
  }

  .segmented {
    display: inline-flex;
    padding: 2px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface-2);
  }

  .segment {
    min-height: 26px;
    padding: 0 10px;
    border-radius: calc(var(--radius) - 2px);
    color: var(--muted);
    font-size: 12px;
  }

  .segment.active {
    background: var(--surface);
    color: var(--text);
    box-shadow: 0 0 0 1px var(--border);
  }

  .select {
    flex: 1;
    min-width: 160px;
    min-height: 32px;
    padding: 0 8px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface-2);
    color: var(--text);
    font-size: 12px;
  }

  .hint {
    margin: 0;
    color: var(--muted);
    font-size: 12px;
  }

  .hint.error {
    color: var(--danger);
  }

  @media (max-width: 560px) {
    .presets {
      grid-template-columns: repeat(2, minmax(0, 1fr));
    }

    .colors {
      grid-template-columns: 1fr;
    }
  }
</style>
