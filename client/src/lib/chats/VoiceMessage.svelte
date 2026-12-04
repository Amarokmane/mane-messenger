<script lang="ts">
  import { onDestroy, tick } from 'svelte';
  import Icon from '../Icon.svelte';
  import type { Attachment } from '../types';
  import { formatSize, originalUrl } from './attachments';
  import { claimPlayback, releasePlayback } from './voice-playback';

  let {
    attachment,
    compact = false,
  }: {
    attachment: Attachment;
    /** Компактный вид для пересылки: без кнопки скорости и с меньшей волной. */
    compact?: boolean;
  } = $props();

  const SPEEDS = [1, 1.5, 2] as const;
  /** Старые аудио без волны — ровные бары. */
  const FALLBACK_BARS: number[] = Array.from({ length: 44 }, () => 30);

  let audio = $state<HTMLAudioElement | null>(null);
  let wave = $state<HTMLDivElement | null>(null);
  let url = $state<string | null>(null);
  let loading = $state(true);
  let playing = $state(false);
  let position = $state(0);
  let runtime = $state(0);
  let speed = $state<(typeof SPEEDS)[number]>(1);
  let error = $state('');

  const bars = $derived(
    attachment.waveform && attachment.waveform.length > 0
      ? attachment.waveform
      : FALLBACK_BARS,
  );
  const duration = $derived(
    runtime > 0 ? runtime : Math.max(0, attachment.durationMs ?? 0),
  );
  const progress = $derived(
    duration > 0 ? Math.min(1, Math.max(0, position / duration)) : 0,
  );

  function clock(ms: number): string {
    const total = Math.max(0, Math.round(ms / 1000));
    const minutes = Math.floor(total / 60);
    const seconds = total % 60;
    return `${minutes}:${String(seconds).padStart(2, '0')}`;
  }

  $effect(() => {
    const sha = attachment.sha;
    let alive = true;

    url = null;
    loading = true;
    error = '';
    position = 0;
    runtime = 0;
    playing = false;

    if (attachment.expired) {
      loading = false;
      error = 'Запись больше не хранится';
      return;
    }

    void originalUrl(sha).then((found) => {
      if (!alive) return;
      loading = false;
      if (!found) {
        error = 'Запись недоступна';
        return;
      }
      url = found;
    });

    return () => {
      alive = false;
    };
  });

  $effect(() => {
    const element = audio;
    if (!element) return;
    // preservesPitch есть не во всех типах lib.dom, но WebView2 его понимает.
    const legacy = element as HTMLAudioElement & { webkitPreservesPitch?: boolean };
    element.preservesPitch = true;
    legacy.webkitPreservesPitch = true;
    element.playbackRate = speed;
  });

  /** Пауза по требованию другого плеера; не трогаем состояние, если уже стоим. */
  function pauseFromOutside(): void {
    audio?.pause();
  }

  async function toggle(): Promise<void> {
    if (!audio || !url) return;
    if (playing) {
      audio.pause();
      return;
    }

    claimPlayback(pauseFromOutside);
    try {
      await audio.play();
    } catch {
      error = 'Не удалось воспроизвести';
    }
  }

  function onLoaded(): void {
    if (!audio) return;
    if (Number.isFinite(audio.duration) && audio.duration > 0) {
      runtime = Math.round(audio.duration * 1000);
    }
    const legacy = audio as HTMLAudioElement & { webkitPreservesPitch?: boolean };
    audio.preservesPitch = true;
    legacy.webkitPreservesPitch = true;
    audio.playbackRate = speed;
  }

  function onTime(): void {
    if (!audio) return;
    position = Math.round(audio.currentTime * 1000);
  }

  function onEnded(): void {
    playing = false;
    position = 0;
    if (audio) audio.currentTime = 0;
    releasePlayback(pauseFromOutside);
  }

  function onError(): void {
    loading = false;
    error = 'Запись недоступна';
  }

  function seekTo(ms: number): void {
    const total = duration;
    if (!audio || total <= 0) return;
    const next = Math.min(total, Math.max(0, ms));
    try {
      audio.currentTime = next / 1000;
      position = next;
    } catch {
      // Метаданные ещё не готовы — позиция обновится после загрузки.
    }
  }

  function seek(event: MouseEvent): void {
    event.stopPropagation();
    const element = wave;
    if (!element || duration <= 0) return;
    const rect = element.getBoundingClientRect();
    if (rect.width <= 0) return;
    const ratio = Math.min(1, Math.max(0, (event.clientX - rect.left) / rect.width));
    seekTo(ratio * duration);
    // Тап по волне не должен прокручивать ленту/выделять сообщение.
    event.preventDefault();
  }

  function onWaveKey(event: KeyboardEvent): void {
    if (duration <= 0) return;
    const step = 5000;
    if (event.key === 'ArrowLeft') {
      event.preventDefault();
      event.stopPropagation();
      seekTo(position - step);
    } else if (event.key === 'ArrowRight') {
      event.preventDefault();
      event.stopPropagation();
      seekTo(position + step);
    } else if (event.key === 'Home') {
      event.preventDefault();
      seekTo(0);
    } else if (event.key === 'End') {
      event.preventDefault();
      seekTo(duration);
    } else if (event.key === ' ' || event.key === 'Enter') {
      event.preventDefault();
      event.stopPropagation();
      void toggle();
    }
  }

  function cycleSpeed(): void {
    const index = SPEEDS.indexOf(speed);
    speed = SPEEDS[(index + 1) % SPEEDS.length];
  }

  async function onPointerDown(event: PointerEvent): Promise<void> {
    // Долгое нажатие в пузыре открывает меню: внутри плеера оно не нужно.
    event.stopPropagation();
    await tick();
  }

  onDestroy(() => {
    audio?.pause();
    releasePlayback(pauseFromOutside);
  });
</script>

<div class="voice" class:compact>
  <button
    type="button"
    class="play"
    title={playing ? 'Пауза' : 'Воспроизвести'}
    aria-label={playing ? 'Пауза' : 'Воспроизвести голосовое'}
    disabled={loading || !url}
    onpointerdown={onPointerDown}
    onclick={(event) => {
      event.stopPropagation();
      void toggle();
    }}
  >
    {#if loading}
      <span class="spinner" aria-hidden="true"></span>
    {:else}
      <Icon name={playing ? 'pause' : 'play'} size={compact ? 13 : 16} />
    {/if}
  </button>

  <div class="body">
    <div
      bind:this={wave}
      class="wave"
      class:loading
      role="slider"
      tabindex="0"
      aria-label="Позиция воспроизведения"
      aria-valuemin={0}
      aria-valuemax={Math.round(duration / 1000)}
      aria-valuenow={Math.round(position / 1000)}
      onpointerdown={onPointerDown}
      onclick={seek}
      onkeydown={onWaveKey}
    >
      {#each bars as level, index (index)}
        <span
          class="bar"
          class:on={(index + 0.5) / bars.length <= progress}
          style:height={`${Math.max(8, Math.min(100, level))}%`}
        ></span>
      {/each}
    </div>

    <div class="meta">
      <span class="time num">{clock(position)} / {clock(duration)}</span>
      <span class="dot" aria-hidden="true">·</span>
      <span class="size">{formatSize(attachment.size)}</span>
      {#if !compact}
        <button
          type="button"
          class="speed"
          title="Скорость воспроизведения"
          aria-label={`Скорость ${speed}×`}
          onpointerdown={onPointerDown}
          onclick={(event) => {
            event.stopPropagation();
            cycleSpeed();
          }}
        >
          {speed}×
        </button>
      {/if}
    </div>
  </div>
</div>

{#if error}
  <span class="error" role="status">{error}</span>
{/if}

<!-- svelte-ignore a11y_media_has_caption -->
<audio
  bind:this={audio}
  class="engine"
  src={url ?? undefined}
  preload="metadata"
  onloadedmetadata={onLoaded}
  ontimeupdate={onTime}
  onplay={() => (playing = true)}
  onpause={() => (playing = false)}
  onended={onEnded}
  onerror={onError}
></audio>

<style>
  .voice {
    display: flex;
    align-items: center;
    gap: 10px;
    width: 100%;
    max-width: 340px;
    min-width: 190px;
    padding: 4px 2px;
  }

  .play {
    flex: none;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 40px;
    height: 40px;
    border: 0;
    border-radius: 50%;
    background: var(--accent);
    color: var(--accent-text);
    cursor: pointer;
    transition: background var(--t) var(--ease), transform var(--t) var(--ease);
  }

  .play:hover:not(:disabled) {
    background: color-mix(in srgb, var(--accent) 86%, var(--text));
  }

  .play:active:not(:disabled) {
    transform: scale(0.96);
  }

  .play:disabled {
    cursor: default;
    opacity: 0.7;
  }

  .body {
    display: flex;
    flex-direction: column;
    gap: 5px;
    min-width: 0;
    flex: 1;
  }

  .wave {
    display: flex;
    align-items: center;
    gap: 2px;
    height: 32px;
    padding: 0 1px;
    cursor: pointer;
    outline: none;
  }

  .wave:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
    border-radius: 4px;
  }

  .bar {
    flex: 1;
    min-width: 2px;
    max-width: 4px;
    border-radius: 2px;
    background: color-mix(in srgb, var(--muted) 52%, transparent);
    transition: background 90ms linear;
  }

  .bar.on {
    background: var(--accent);
  }

  .wave.loading .bar {
    opacity: 0.55;
  }

  .meta {
    display: flex;
    align-items: center;
    gap: 5px;
    color: var(--muted);
    font-size: 11.5px;
    line-height: 14px;
    white-space: nowrap;
  }

  .time {
    color: color-mix(in srgb, var(--muted) 88%, var(--text));
  }

  .dot {
    opacity: 0.6;
  }

  .speed {
    margin-left: auto;
    height: 20px;
    padding: 0 6px;
    border: 1px solid color-mix(in srgb, var(--border) 80%, transparent);
    border-radius: 7px;
    background: transparent;
    color: var(--muted);
    font: inherit;
    font-size: 10.5px;
    font-weight: 600;
    line-height: 1;
    cursor: pointer;
  }

  .speed:hover {
    color: var(--text);
    border-color: color-mix(in srgb, var(--accent) 50%, var(--border));
  }

  .spinner {
    width: 15px;
    height: 15px;
    border: 2px solid color-mix(in srgb, var(--accent-text) 40%, transparent);
    border-top-color: var(--accent-text);
    border-radius: 50%;
    animation: spin 0.8s linear infinite;
  }

  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }

  .compact {
    gap: 8px;
    max-width: 280px;
    min-width: 170px;
  }

  .compact .play {
    width: 30px;
    height: 30px;
  }

  .compact .wave {
    height: 24px;
  }

  .compact .meta {
    font-size: 10.5px;
  }

  .error {
    display: block;
    margin-top: 2px;
    color: var(--danger);
    font-size: 11px;
    line-height: 14px;
  }

  .engine {
    display: none;
  }
</style>
