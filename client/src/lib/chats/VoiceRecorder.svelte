<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import Icon from '../Icon.svelte';
  import { formatSize, type RecordedVoice } from './attachments';

  let {
    onsend,
    onclose,
  }: {
    /** Загрузить и отправить; false — остаться в диалоге с ошибкой. */
    onsend: (voice: RecordedVoice) => Promise<boolean>;
    onclose: () => void;
  } = $props();

  /** M21: лимиты записи — 5 минут и 25 МБ. */
  const MAX_MS = 5 * 60 * 1000;
  const MAX_BYTES = 25 * 1024 * 1024;
  const LIVE_BARS = 30;
  const WAVE_BARS = 48;
  const MIME_CANDIDATES = [
    'audio/webm;codecs=opus',
    'audio/webm',
    'audio/ogg;codecs=opus',
  ];

  type Phase = 'starting' | 'recording' | 'review' | 'sending' | 'error';

  let phase = $state<Phase>('starting');
  let elapsed = $state(0);
  let live = $state<number[]>(Array.from({ length: LIVE_BARS }, () => 6));
  let pending = $state<RecordedVoice | null>(null);
  let error = $state('');
  let note = $state('');

  let recorder: MediaRecorder | null = null;
  let stream: MediaStream | null = null;
  let context: AudioContext | null = null;
  let analyser: AnalyserNode | null = null;
  let source: MediaStreamAudioSourceNode | null = null;
  let chunks: BlobPart[] = [];
  let samples: number[] = [];
  let bytes = 0;
  let startedAt = 0;
  let frame = 0;
  let ticker: number | null = null;
  let lastSample = 0;
  let stopping = false;
  let cancelled = false;
  let sendAfterStop = false;
  let sendAfterLimit = '';

  function clock(ms: number): string {
    const total = Math.max(0, Math.round(ms / 1000));
    return `${Math.floor(total / 60)}:${String(total % 60).padStart(2, '0')}`;
  }

  function pickMime(): string {
    if (typeof MediaRecorder === 'undefined') return '';
    return MIME_CANDIDATES.find((type) => MediaRecorder.isTypeSupported(type)) ?? '';
  }

  function extensionFor(mime: string): string {
    if (mime.includes('ogg')) return 'ogg';
    if (mime.includes('mp4')) return 'm4a';
    return 'webm';
  }

  /** RMS/пик кадра → 0–100; логарифмическая кривая делает речь различимой. */
  function levelOf(): number {
    if (!analyser) return 6;
    const data = new Uint8Array(analyser.fftSize);
    analyser.getByteTimeDomainData(data);

    let peak = 0;
    let energy = 0;
    for (const value of data) {
      const sample = (value - 128) / 128;
      peak = Math.max(peak, Math.abs(sample));
      energy += sample * sample;
    }

    const rms = Math.sqrt(energy / data.length);
    const raw = Math.max(peak * 0.62, rms * 1.9);
    return Math.max(0, Math.min(100, Math.round(Math.pow(raw, 0.62) * 100)));
  }

  function pumpFrame(now: number): void {
    if (phase !== 'recording') return;

    if (now - lastSample >= 75) {
      lastSample = now;
      const level = levelOf();
      samples.push(level);
      live = [...live.slice(1), level];
    }

    frame = requestAnimationFrame(pumpFrame);
  }

  function startTicker(): void {
    if (ticker !== null) window.clearInterval(ticker);
    ticker = window.setInterval(() => {
      if (phase !== 'recording') return;
      elapsed = Math.min(MAX_MS, Math.round(performance.now() - startedAt));
      if (elapsed >= MAX_MS) stopRecording('limit');
    }, 100);
  }

  function cleanupAudio(): void {
    if (frame) cancelAnimationFrame(frame);
    frame = 0;
    if (ticker !== null) window.clearInterval(ticker);
    ticker = null;

    source?.disconnect();
    source = null;
    analyser = null;
    stream?.getTracks().forEach((track) => track.stop());
    stream = null;

    if (context) {
      void context.close().catch(() => undefined);
      context = null;
    }
  }

  function resample(values: number[], count: number): number[] {
    if (values.length === 0) return Array.from({ length: count }, () => 6);
    const result: number[] = [];
    for (let index = 0; index < count; index += 1) {
      const from = Math.floor((index * values.length) / count);
      const to = Math.max(from + 1, Math.floor(((index + 1) * values.length) / count));
      let peak = 0;
      for (let at = from; at < to && at < values.length; at += 1) {
        peak = Math.max(peak, values[at]);
      }
      result.push(Math.max(0, Math.min(100, peak)));
    }
    return result;
  }

  async function start(): Promise<void> {
    phase = 'starting';
    error = '';
    note = '';
    elapsed = 0;
    live = Array.from({ length: LIVE_BARS }, () => 6);
    chunks = [];
    samples = [];
    bytes = 0;
    stopping = false;
    cancelled = false;
    sendAfterStop = false;
    sendAfterLimit = '';
    pending = null;

    if (
      typeof navigator === 'undefined' ||
      !navigator.mediaDevices?.getUserMedia ||
      typeof MediaRecorder === 'undefined'
    ) {
      phase = 'error';
      error = 'Запись голосовых не поддерживается';
      return;
    }

    try {
      stream = await navigator.mediaDevices.getUserMedia({ audio: true });
    } catch (cause) {
      if (cancelled) return;
      phase = 'error';
      const name = cause instanceof DOMException ? cause.name : '';
      error =
        name === 'NotAllowedError' || name === 'SecurityError'
          ? 'Нет доступа к микрофону'
          : name === 'NotFoundError'
            ? 'Микрофон не найден'
            : 'Не удалось включить микрофон';
      return;
    }

    if (cancelled) {
      stream.getTracks().forEach((track) => track.stop());
      stream = null;
      return;
    }

    try {
      const Audio = window.AudioContext ?? (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
      if (!Audio) throw new Error('AudioContext');
      context = new Audio();
      await context.resume();
      analyser = context.createAnalyser();
      analyser.fftSize = 1024;
      analyser.smoothingTimeConstant = 0.65;
      source = context.createMediaStreamSource(stream);
      source.connect(analyser);
    } catch {
      cleanupAudio();
      if (cancelled) return;
      phase = 'error';
      error = 'Не удалось запустить анализ микрофона';
      return;
    }

    if (cancelled) {
      cleanupAudio();
      return;
    }

    try {
      const mime = pickMime();
      recorder = new MediaRecorder(stream, mime ? { mimeType: mime } : undefined);
    } catch {
      cleanupAudio();
      phase = 'error';
      error = 'Не удалось начать запись';
      return;
    }

    recorder.addEventListener('dataavailable', (event) => {
      if (event.data.size === 0) return;
      chunks.push(event.data);
      bytes += event.data.size;
      if (bytes > MAX_BYTES && !stopping) {
        stopRecording('size');
      }
    });

    recorder.addEventListener('stop', finish);

    startedAt = performance.now();
    lastSample = 0;
    recorder.start(200);
    phase = 'recording';
    startTicker();
    frame = requestAnimationFrame(pumpFrame);
  }

  /** Останавливает запись; onstop создаёт файл и переводит в review. */
  function stopRecording(reason: 'send' | 'limit' | 'size' | 'review'): void {
    if (stopping) return;
    stopping = true;
    sendAfterStop = reason === 'send';
    sendAfterLimit = reason === 'limit' ? 'Лимит 5 минут — запись остановлена' : '';

    elapsed = Math.min(MAX_MS, Math.round(performance.now() - startedAt));
    if (frame) cancelAnimationFrame(frame);
    frame = 0;
    if (ticker !== null) window.clearInterval(ticker);
    ticker = null;

    // Последний уровень не теряем: короткая запись тоже получает волну.
    if (samples.length === 0) samples.push(Math.max(6, levelOf()));

    if (recorder && recorder.state !== 'inactive') {
      try {
        recorder.stop();
      } catch {
        finish();
      }
    } else {
      finish();
    }

    if (reason === 'size') {
      // Байты уже превысили лимит: отправлять нельзя, onstop только уберёт UI.
      sendAfterStop = false;
      sendAfterLimit = '';
      error = `Запись больше ${formatSize(MAX_BYTES)}`;
    }
  }

  function finish(): void {
    if (cancelled) {
      cleanupAudio();
      return;
    }

    // Сервер проверяет сигнатуру по точному MIME: codecs=opus в тип не берём.
    const mime = (recorder?.mimeType || 'audio/webm').split(';')[0].trim();
    recorder = null;
    cleanupAudio();
    stopping = false;

    if (bytes > MAX_BYTES) {
      phase = 'error';
      error = `Запись больше ${formatSize(MAX_BYTES)} — попробуйте короче`;
      return;
    }

    const blob = new Blob(chunks, { type: mime });
    if (blob.size === 0) {
      phase = 'error';
      error = 'Запись пустая — попробуйте ещё раз';
      return;
    }

    const durationMs = Math.max(100, Math.min(MAX_MS, elapsed));
    const file = new File(
      [blob],
      `voice-${new Date().toISOString().replace(/[:.]/g, '-')}.${extensionFor(mime)}`,
      { type: mime },
    );

    pending = {
      file,
      durationMs,
      waveform: resample(samples, WAVE_BARS),
    };
    phase = 'review';
    note = sendAfterLimit;

    if (sendAfterStop) {
      sendAfterStop = false;
      void sendPending();
    }
  }

  async function sendPending(): Promise<void> {
    if (!pending || phase === 'sending') return;

    phase = 'sending';
    error = '';
    let ok = false;
    try {
      ok = await onsend(pending);
    } catch {
      ok = false;
    }

    if (ok) {
      onclose();
      return;
    }

    phase = 'review';
    error = 'Не удалось отправить голосовое';
  }

  function cancel(): void {
    cancelled = true;
    stopping = true;
    if (frame) cancelAnimationFrame(frame);
    frame = 0;
    if (ticker !== null) window.clearInterval(ticker);
    ticker = null;

    try {
      if (recorder && recorder.state !== 'inactive') recorder.stop();
    } catch {
      // Микрофон уже освобождён — отмена всё равно не загружает файл.
    }
    recorder = null;
    cleanupAudio();
    onclose();
  }

  function onKey(event: KeyboardEvent): void {
    if (event.key !== 'Escape') return;
    event.preventDefault();
    event.stopPropagation();
    cancel();
  }

  const shownBars = $derived(
    phase === 'review' || phase === 'sending'
      ? pending?.waveform ?? live
      : live,
  );

  onMount(() => {
    void start();
  });

  onDestroy(() => {
    cancelled = true;
    stopping = true;
    if (frame) cancelAnimationFrame(frame);
    if (ticker !== null) window.clearInterval(ticker);
    try {
      if (recorder && recorder.state !== 'inactive') recorder.stop();
    } catch {
      // Ничего не делаем: компонент уже уничтожается.
    }
    recorder = null;
    cleanupAudio();
  });
</script>

<svelte:window onkeydown={onKey} />

<div class="recorder" class:error={phase === 'error'} role="group" aria-label="Запись голосового">
  <span class="dot" class:live={phase === 'recording'} aria-hidden="true"></span>

  {#if phase === 'starting'}
    <span class="hint">Включаем микрофон…</span>
  {:else if phase === 'error'}
    <span class="hint danger" role="alert">{error}</span>
  {:else}
    <span class="timer num">{clock(elapsed)}</span>
    <span class="hint limit">/ {clock(MAX_MS)}</span>

    <div class="wave" class:pending={phase !== 'recording'} aria-hidden="true">
      {#each shownBars as level, index (index)}
        <span class="bar" style:height={`${Math.max(6, Math.min(100, level))}%`}></span>
      {/each}
    </div>

    {#if phase === 'review' || phase === 'sending'}
      <span class="size">{pending ? formatSize(pending.file.size) : ''}</span>
    {/if}
  {/if}

  <div class="actions">
    {#if phase === 'error'}
      <button type="button" class="action" title="Попробовать снова" aria-label="Попробовать снова" onclick={start}>
        <Icon name="mic" size={17} />
      </button>
      <button type="button" class="action" title="Закрыть" aria-label="Закрыть" onclick={onclose}>
        <Icon name="close" size={17} />
      </button>
    {:else if phase === 'review' || phase === 'sending'}
      <button
        type="button"
        class="action"
        title="Удалить запись"
        aria-label="Удалить запись"
        disabled={phase === 'sending'}
        onclick={cancel}
      >
        <Icon name="trash" size={17} />
      </button>
      <button
        type="button"
        class="action send"
        title="Отправить голосовое"
        aria-label="Отправить голосовое"
        disabled={phase === 'sending'}
        onclick={() => void sendPending()}
      >
        {#if phase === 'sending'}
          <span class="spinner" aria-hidden="true"></span>
        {:else}
          <Icon name="send" size={17} />
        {/if}
      </button>
    {:else}
      <button
        type="button"
        class="action"
        title="Отменить запись"
        aria-label="Отменить запись"
        onclick={cancel}
      >
        <Icon name="trash" size={17} />
      </button>
      <button
        type="button"
        class="action send"
        title="Отправить голосовое"
        aria-label="Отправить голосовое"
        disabled={phase !== 'recording'}
        onclick={() => stopRecording('send')}
      >
        <Icon name="send" size={17} />
      </button>
    {/if}
  </div>
</div>

{#if note}
  <p class="note" role="status">{note}</p>
{/if}

<style>
  .recorder {
    display: flex;
    align-items: center;
    gap: 8px;
    min-height: 48px;
    padding: 6px 8px 6px 12px;
    border: 1px solid color-mix(in srgb, var(--accent) 32%, var(--border));
    border-radius: var(--radius-panel);
    background: var(--surface);
    box-shadow: var(--shadow-float);
  }

  .recorder.error {
    border-color: color-mix(in srgb, var(--danger) 42%, var(--border));
  }

  .dot {
    flex: none;
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: color-mix(in srgb, var(--muted) 55%, transparent);
  }

  .dot.live {
    background: var(--danger);
    animation: blink 1.2s ease-in-out infinite;
  }

  @keyframes blink {
    0%,
    100% {
      opacity: 1;
    }
    50% {
      opacity: 0.3;
    }
  }

  .timer {
    flex: none;
    min-width: 34px;
    color: var(--text);
    font-size: 12.5px;
    font-weight: 600;
    line-height: 16px;
  }

  .hint {
    flex: none;
    color: var(--muted);
    font-size: 11.5px;
    line-height: 16px;
  }

  .hint.limit {
    margin-left: -4px;
  }

  .danger {
    color: var(--danger);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .wave {
    display: flex;
    align-items: center;
    gap: 2px;
    flex: 1;
    min-width: 40px;
    height: 28px;
    overflow: hidden;
  }

  .bar {
    flex: 1;
    min-width: 2px;
    max-width: 4px;
    border-radius: 2px;
    background: var(--accent);
    opacity: 0.78;
  }

  .wave.pending .bar {
    opacity: 0.55;
  }

  .size {
    flex: none;
    color: var(--muted);
    font-size: 11px;
  }

  .actions {
    display: flex;
    align-items: center;
    gap: 4px;
    flex: none;
  }

  .action {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 34px;
    height: 34px;
    border: 0;
    border-radius: 50%;
    background: transparent;
    color: var(--muted);
    cursor: pointer;
    transition: background var(--t) var(--ease), color var(--t) var(--ease);
  }

  .action:hover:not(:disabled) {
    background: var(--surface-2);
    color: var(--text);
  }

  .action.send {
    background: var(--accent);
    color: var(--accent-text);
  }

  .action.send:hover:not(:disabled) {
    background: color-mix(in srgb, var(--accent) 86%, var(--text));
    color: var(--accent-text);
  }

  .action:disabled {
    opacity: 0.55;
    cursor: default;
  }

  .spinner {
    width: 14px;
    height: 14px;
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

  .note {
    margin: 6px 0 0 2px;
    color: var(--muted);
    font-size: 11.5px;
    line-height: 16px;
  }
</style>
