<script lang="ts">
  import { onMount } from 'svelte';
  import { toAppError } from '../ipc';
  import { transport } from '../transport';
  import { adminErrorText, formatBytes, formatPercent } from './format';
  import type { AdminMetricSample } from './types';

  /** Окна истории, минуты. */
  const WINDOWS = [5, 15, 30] as const;
  /** Автообновление: не чаще раза в 30 с. */
  const REFRESH_MS = 30_000;
  /** Защита от случайного шквала запросов. */
  const MIN_REFRESH_MS = 10_000;

  const W = 300;
  const H = 64;
  const PAD = 2;

  interface Props {
    /** Ненулевое значение — сигнал «Обновить» со страницы статистики. */
    refreshToken?: number | null;
  }

  interface ChartView {
    key: string;
    title: string;
    line: string;
    area: string;
    now: string;
    low: string;
    high: string;
  }

  let { refreshToken = null }: Props = $props();

  let minutes = $state<number>(5);
  let samples = $state<AdminMetricSample[]>([]);
  let stepSec = $state(10);
  let loading = $state(true);
  let error = $state('');
  let updatedAt = $state<number | null>(null);

  let requestSeq = 0;
  let lastLoadAt = 0;
  let lastToken: number | null = null;

  function clampPercent(value: number): number {
    return Math.min(100, Math.max(0, value));
  }

  function ordered(list: AdminMetricSample[]): AdminMetricSample[] {
    return [...list].sort((a, b) => a.ts - b.ts);
  }

  async function load(force = false): Promise<void> {
    if (!force && Date.now() - lastLoadAt < MIN_REFRESH_MS) return;

    const ticket = ++requestSeq;
    loading = true;

    try {
      const response = await transport.adminMetrics(minutes);
      if (ticket !== requestSeq) return;

      samples = ordered(response.items ?? []);
      if (Number.isFinite(response.step_sec) && response.step_sec > 0) {
        stepSec = response.step_sec;
      }
      error = '';
      updatedAt = Date.now();
    } catch (caught) {
      if (ticket !== requestSeq) return;
      error = adminErrorText(toAppError(caught));
    } finally {
      if (ticket === requestSeq) {
        loading = false;
        lastLoadAt = Date.now();
      }
    }
  }

  function selectWindow(value: number): void {
    if (value === minutes) return;
    minutes = value;
    void load(true);
  }

  function series(pick: (sample: AdminMetricSample) => number | null): number[] {
    return samples
      .map(pick)
      .filter((value): value is number => value !== null && Number.isFinite(value));
  }

  function spark(
    values: number[],
    format: (value: number) => string,
    axis?: [number, number],
  ): ChartView | null {
    if (values.length < 2) return null;

    const dataLow = Math.min(...values);
    const dataHigh = Math.max(...values);
    let low = axis ? axis[0] : dataLow;
    let high = axis ? axis[1] : dataHigh;

    if (!axis && !(high > low)) {
      const bump = Math.abs(high) > 0 ? Math.abs(high) * 0.05 : 1;
      low -= bump;
      high += bump;
    }

    const span = high - low || 1;
    const points = values.map((value, index) => {
      const x = (index / (values.length - 1)) * W;
      const y = PAD + (1 - (value - low) / span) * (H - PAD * 2);
      return `${x.toFixed(1)},${y.toFixed(1)}`;
    });

    const line = `M${points.join(' L')}`;
    const area = `${line} L${W},${H - PAD} L0,${H - PAD} Z`;

    return {
      key: '',
      title: '',
      line,
      area,
      now: format(values[values.length - 1]),
      low: format(dataLow),
      high: format(dataHigh),
    };
  }

  const percent = (value: number): string => formatPercent(value, 100);

  const charts = $derived.by((): ChartView[] => {
    if (samples.length < 2) return [];

    const cpu = series((sample) =>
      Number.isFinite(sample.cpu_percent) ? clampPercent(sample.cpu_percent) : null,
    );
    const memory = series((sample) => {
      const total = sample.mem_total_bytes;
      const used = sample.mem_used_bytes;
      if (!Number.isFinite(total) || total <= 0 || !Number.isFinite(used) || used < 0) return null;
      return clampPercent((used / total) * 100);
    });
    const disk = series((sample) =>
      Number.isFinite(sample.disk_free_bytes) && sample.disk_free_bytes >= 0
        ? sample.disk_free_bytes
        : null,
    );

    const views: ChartView[] = [];
    const cpuView = spark(cpu, percent, [0, 100]);
    const memoryView = spark(memory, percent, [0, 100]);
    const diskView = spark(disk, formatBytes);

    if (cpuView) views.push({ ...cpuView, key: 'cpu', title: 'ЦП, %' });
    if (memoryView) views.push({ ...memoryView, key: 'memory', title: 'Память, %' });
    if (diskView) views.push({ ...diskView, key: 'disk', title: 'Свободно на диске' });
    return views;
  });

  const stepLabel = $derived(stepSec >= 60 ? `${Math.round(stepSec / 60)} мин` : `${stepSec} с`);

  const updatedLabel = $derived(
    updatedAt
      ? new Date(updatedAt).toLocaleTimeString('ru-RU', {
          hour: '2-digit',
          minute: '2-digit',
          second: '2-digit',
        })
      : '—',
  );

  $effect(() => {
    const token = refreshToken;
    if (token === lastToken) return;

    const first = lastToken === null;
    lastToken = token;
    if (first) return;

    void load(true);
  });

  onMount(() => {
    void load(true);
    const timer = setInterval(() => {
      if (!document.hidden) void load();
    }, REFRESH_MS);

    return () => clearInterval(timer);
  });
</script>

<section class="admin-metrics" aria-label="Динамика нагрузки">
  <div class="admin-metrics-head">
    <div class="admin-metrics-copy">
      <h2 class="admin-panel-title">Нагрузка за {minutes} мин</h2>
      <p class="admin-metrics-sub">
        Шаг {stepLabel} · обновлено {updatedLabel}
      </p>
    </div>

    <div class="admin-seg" role="group" aria-label="Окно истории">
      {#each WINDOWS as window (window)}
        <button
          type="button"
          class="admin-seg-btn"
          class:active={minutes === window}
          aria-pressed={minutes === window}
          onclick={() => selectWindow(window)}
        >
          {window} мин
        </button>
      {/each}
    </div>
  </div>

  {#if error}
    <p class="admin-metrics-error" role="alert">{error}</p>
  {/if}

  {#if samples.length < 2 || charts.length === 0}
    <div class="admin-metrics-empty" aria-live="polite">
      <span class="admin-metrics-empty-title">Собираем данные…</span>
      <span class="admin-metrics-empty-text">
        {samples.length < 2
          ? loading
            ? 'Запрашиваем историю нагрузки.'
            : `Нужно хотя бы два сэмпла с шагом ${stepLabel}.`
          : 'В сэмплах нет числовых значений — ждём следующее обновление.'}
      </span>
    </div>
  {:else}
    <div class="admin-charts">
      {#each charts as chart (chart.key)}
        <figure class="admin-chart">
          <figcaption class="admin-chart-title">{chart.title}</figcaption>
          <span class="admin-chart-now">{chart.now}</span>

          <svg
            class="admin-chart-svg"
            viewBox={`0 0 ${W} ${H}`}
            preserveAspectRatio="none"
            role="img"
            aria-label={`${chart.title}: сейчас ${chart.now}, минимум ${chart.low}, максимум ${chart.high}`}
          >
            <line class="admin-chart-grid" x1="0" y1={PAD} x2={W} y2={PAD}></line>
            <line class="admin-chart-grid" x1="0" y1={H / 2} x2={W} y2={H / 2}></line>
            <line class="admin-chart-grid" x1="0" y1={H - PAD} x2={W} y2={H - PAD}></line>
            <path class="admin-chart-area" d={chart.area}></path>
            <path class="admin-chart-line" d={chart.line}></path>
          </svg>

          <div class="admin-chart-meta">
            <span>мин {chart.low}</span>
            <span>макс {chart.high}</span>
          </div>
        </figure>
      {/each}
    </div>
  {/if}
</section>
