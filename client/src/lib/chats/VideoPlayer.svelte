<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import Icon from '../Icon.svelte';
  import { hasTauriBridge, invoke } from '../ipc';

  let {
    src,
    name,
    poster,
    compact = false,
  }: {
    src: string;
    name: string;
    poster?: string;
    /** Компактный вариант для карточки в ленте. */
    compact?: boolean;
  } = $props();

  let player = $state<HTMLDivElement | null>(null);
  let video = $state<HTMLVideoElement | null>(null);
  let fullscreen = $state(false);
  let playing = $state(false);
  let current = $state(0);
  let duration = $state(0);
  let muted = $state(false);
  let failed = $state(false);
  let controls = $state(true);
  let hideTimer: number | null = null;

  const android =
    typeof navigator !== 'undefined' && /Android/i.test(navigator.userAgent);

  function markFullscreen(value: boolean): void {
    (window as Window & { __mmVideoFullscreen?: boolean }).__mmVideoFullscreen = value;
  }

  function formatTime(value: number): string {
    if (!Number.isFinite(value) || value < 0) return '0:00';
    const total = Math.floor(value);
    return `${Math.floor(total / 60)}:${String(total % 60).padStart(2, '0')}`;
  }

  function scheduleHide(): void {
    if (hideTimer !== null) window.clearTimeout(hideTimer);
    hideTimer = null;
    if (!playing) return;
    hideTimer = window.setTimeout(() => {
      controls = false;
      hideTimer = null;
    }, 2600);
  }

  function reveal(): void {
    controls = true;
    scheduleHide();
  }

  async function toggle(): Promise<void> {
    if (!video) return;
    if (video.paused) {
      try {
        await video.play();
      } catch {
        failed = true;
      }
    } else {
      video.pause();
    }
  }

  function seek(event: Event): void {
    if (!video) return;
    const value = Number((event.currentTarget as HTMLInputElement).value);
    if (Number.isFinite(value)) video.currentTime = value;
  }

  function toggleMute(): void {
    if (!video) return;
    video.muted = !video.muted;
    muted = video.muted;
  }

  function onTime(): void {
    if (!video) return;
    current = video.currentTime;
  }

  function onLoaded(): void {
    if (!video) return;
    duration = Number.isFinite(video.duration) ? video.duration : 0;
    failed = false;
  }

  async function enterFullscreen(): Promise<void> {
    if (android && hasTauriBridge()) {
      try {
        await invoke('set_video_fullscreen', { enter: true });
        fullscreen = true;
        markFullscreen(true);
      } catch {
        fullscreen = false;
        markFullscreen(false);
      }
      return;
    }

    try {
      await player?.requestFullscreen?.();
      fullscreen = true;
      markFullscreen(true);
    } catch {
      fullscreen = false;
      markFullscreen(false);
    }
  }

  async function exitFullscreen(): Promise<void> {
    if (android && hasTauriBridge()) {
      try {
        await invoke('set_video_fullscreen', { enter: false });
      } catch {
        // Ориентацию всё равно вернём при следующем входе/выходе.
      }
      fullscreen = false;
      markFullscreen(false);
      return;
    }

    if (document.fullscreenElement) {
      try {
        await document.exitFullscreen();
      } catch {
        // ignore
      }
    }
    fullscreen = false;
    markFullscreen(false);
  }

  function toggleFullscreen(): void {
    void (fullscreen ? exitFullscreen() : enterFullscreen());
  }

  onMount(() => {
    scheduleHide();

    const onFullscreenChange = (): void => {
      if (!android) fullscreen = Boolean(document.fullscreenElement);
    };
    document.addEventListener('fullscreenchange', onFullscreenChange);

    // В полноэкранном видео Back сначала выходит из него, а не закрывает чат.
    const onBack = (event: Event): void => {
      if (!fullscreen) return;
      event.preventDefault();
      event.stopImmediatePropagation();
      void exitFullscreen();
    };
    window.addEventListener('mm-back', onBack, true);

    return () => {
      if (hideTimer !== null) window.clearTimeout(hideTimer);
      document.removeEventListener('fullscreenchange', onFullscreenChange);
      window.removeEventListener('mm-back', onBack, true);
      if (fullscreen) void exitFullscreen();
      markFullscreen(false);
    };
  });

  onDestroy(() => {
    if (hideTimer !== null) window.clearTimeout(hideTimer);
    if (fullscreen) void exitFullscreen();
    markFullscreen(false);
  });
</script>

<div
  bind:this={player}
  class="player"
  class:compact
  class:fullscreen
  class:failed
  role="group"
  aria-label={name}
  onpointermove={reveal}
  onpointerdown={reveal}
>
  <!-- svelte-ignore a11y_media_has_caption -->
  <video
    bind:this={video}
    {src}
    {poster}
    playsinline
    preload="metadata"
    aria-label={name}
    onloadedmetadata={onLoaded}
    ondurationchange={onLoaded}
    ontimeupdate={onTime}
    onplay={() => {
      playing = true;
      reveal();
    }}
    onpause={() => {
      playing = false;
      controls = true;
    }}
    onended={() => {
      playing = false;
      controls = true;
    }}
    onvolumechange={() => (muted = video?.muted ?? false)}
    onerror={() => (failed = true)}
    onclick={toggle}
  ></video>

  {#if failed}
    <div class="hint" role="status">Видео не удалось воспроизвести</div>
  {:else if duration === 0}
    <div class="hint loading" role="status">
      <span class="spinner" aria-hidden="true"></span>
      Загрузка видео…
    </div>
  {/if}

  <div class="controls" class:visible={controls || !playing}>
    <button
      type="button"
      class="icon-btn"
      title={playing ? 'Пауза' : 'Воспроизвести'}
      aria-label={playing ? 'Пауза' : 'Воспроизвести'}
      onclick={(event) => {
        event.stopPropagation();
        void toggle();
      }}
    >
      <Icon name={playing ? 'pause' : 'play'} size={16} />
    </button>

    <span class="time">{formatTime(current)}</span>

    <input
      class="seek"
      type="range"
      min="0"
      max={duration || 0}
      step="0.1"
      value={current}
      aria-label="Позиция видео"
      oninput={seek}
      onpointerdown={(event) => event.stopPropagation()}
    />

    <span class="time">{formatTime(duration)}</span>

    <button
      type="button"
      class="icon-btn"
      title={muted ? 'Включить звук' : 'Выключить звук'}
      aria-label={muted ? 'Включить звук' : 'Выключить звук'}
      onclick={(event) => {
        event.stopPropagation();
        toggleMute();
      }}
    >
      {#if muted}
        <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="M11 5 6 9H3v6h3l5 4V5Z" />
          <path d="m16 9 5 6M21 9l-5 6" />
        </svg>
      {:else}
        <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="M11 5 6 9H3v6h3l5 4V5Z" />
          <path d="M15.5 8.5a5 5 0 0 1 0 7M18 6a8.5 8.5 0 0 1 0 12" />
        </svg>
      {/if}
    </button>

    <button
      type="button"
      class="icon-btn"
      title={fullscreen ? 'Выйти из полноэкранного режима' : 'На весь экран'}
      aria-label={fullscreen ? 'Выйти из полноэкранного режима' : 'На весь экран'}
      onclick={(event) => {
        event.stopPropagation();
        toggleFullscreen();
      }}
    >
      {#if fullscreen}
        <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="M9 3v6H3M15 3v6h6M9 21v-6H3M15 21v-6h6" />
        </svg>
      {:else}
        <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="M3 9V3h6M21 9V3h-6M3 15v6h6M21 15v6h-6" />
        </svg>
      {/if}
    </button>
  </div>
</div>

<style>
  .player {
    position: relative;
    display: flex;
    align-items: center;
    justify-content: center;
    width: 100%;
    height: 100%;
    min-height: 0;
    overflow: hidden;
    border-radius: 8px;
    background: #000;
  }

  .player.compact {
    width: 100%;
    height: auto;
    max-height: 320px;
    aspect-ratio: 16 / 9;
  }

  .player.fullscreen {
    position: fixed;
    inset: 0;
    z-index: 200;
    width: 100vw;
    height: 100dvh;
    max-height: none;
    border-radius: 0;
  }

  .player.fullscreen .controls {
    right: max(10px, env(safe-area-inset-right));
    bottom: max(10px, env(safe-area-inset-bottom));
    left: max(10px, env(safe-area-inset-left));
  }

  video {
    display: block;
    width: 100%;
    height: 100%;
    max-width: 100%;
    max-height: 100%;
    object-fit: contain;
    background: #000;
    cursor: pointer;
  }

  .controls {
    position: absolute;
    right: 10px;
    bottom: 10px;
    left: 10px;
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 7px 9px;
    border: 1px solid rgba(255, 255, 255, 0.12);
    border-radius: 12px;
    background: color-mix(in srgb, var(--bg, #111) 76%, transparent);
    box-shadow: 0 10px 26px rgba(0, 0, 0, 0.35);
    color: var(--text, #f2f3f5);
    opacity: 0;
    pointer-events: none;
    transform: translateY(4px);
    transition:
      opacity 160ms ease,
      transform 160ms ease;
    backdrop-filter: blur(14px);
  }

  .controls.visible {
    opacity: 1;
    pointer-events: auto;
    transform: none;
  }

  .icon-btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 28px;
    height: 28px;
    flex: none;
    border: 0;
    border-radius: 8px;
    background: transparent;
    color: inherit;
    cursor: pointer;
  }

  .icon-btn:hover {
    background: rgba(255, 255, 255, 0.1);
  }

  .time {
    flex: none;
    min-width: 32px;
    font-size: 11px;
    font-variant-numeric: tabular-nums;
    opacity: 0.72;
    text-align: center;
  }

  .seek {
    flex: 1;
    min-width: 40px;
    height: 18px;
    margin: 0;
    accent-color: var(--accent, #7aa2ff);
    cursor: pointer;
  }

  .hint {
    position: absolute;
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 8px 12px;
    border-radius: 10px;
    background: rgba(0, 0, 0, 0.55);
    color: rgba(242, 243, 245, 0.8);
    font-size: 12px;
    pointer-events: none;
  }

  .spinner {
    width: 12px;
    height: 12px;
    border: 2px solid rgba(255, 255, 255, 0.25);
    border-top-color: rgba(255, 255, 255, 0.9);
    border-radius: 50%;
    animation: spin 0.8s linear infinite;
  }

  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }
</style>
