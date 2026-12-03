<script lang="ts">
  import { onMount } from 'svelte';
  import { toAppError } from '../ipc';
  import { transport } from '../transport';
  import AdminIcon from './AdminIcon.svelte';
  import AdminMetricsCharts from './AdminMetricsCharts.svelte';
  import {
    adminErrorText,
    formatBytes,
    formatDateTime,
    formatPercent,
    formatUptime,
  } from './format';
  import type { AdminStats } from './types';

  let stats = $state<AdminStats | null>(null);
  let loading = $state(true);
  let error = $state('');
  let snapshotAt = $state<number | null>(null);

  function count(value: number): string {
    return value.toLocaleString('ru-RU');
  }

  function available(value: number): boolean {
    return Number.isFinite(value) && value > 0;
  }

  function clamp01(value: number): number {
    return Math.min(1, Math.max(0, value));
  }

  function usersWord(value: number): string {
    return value % 10 === 1 && value % 100 !== 11 ? 'пользователя' : 'пользователей';
  }

  async function load(): Promise<void> {
    loading = true;
    error = '';

    try {
      stats = await transport.adminStats();
      snapshotAt = Date.now();
    } catch (caught) {
      error = adminErrorText(toAppError(caught));
    } finally {
      loading = false;
    }
  }

  const topTiles = $derived.by(() => {
    if (!stats) return [];

    return [
      {
        label: 'В сети',
        value: count(stats.users_online),
        hint: `из ${count(stats.users_total)} ${usersWord(stats.users_total)}`,
      },
      {
        label: 'Пользователи',
        value: count(stats.users_total),
        hint: stats.users_24h > 0 ? `+${count(stats.users_24h)} за 24 ч` : 'без новых за 24 ч',
      },
      {
        label: 'Сообщения',
        value: count(stats.messages_total),
        hint: stats.messages_24h > 0 ? `+${count(stats.messages_24h)} за 24 ч` : 'нет новых за 24 ч',
      },
      {
        label: 'Беседы',
        value: count(stats.conversations_total),
        hint: 'всего в базе',
      },
    ];
  });

  const diskInfo = $derived.by(() => {
    if (!stats) return null;

    const { disk_total_bytes: total, disk_free_bytes: free } = stats;
    if (!available(total) || !Number.isFinite(free) || free < 0) {
      return { value: '—', hint: 'нет данных', ratio: null as number | null };
    }

    const used = Math.max(0, total - free);
    return {
      value: formatBytes(free),
      hint: `занято ${formatBytes(used)} из ${formatBytes(total)}`,
      ratio: clamp01(used / total),
    };
  });

  const memoryInfo = $derived.by(() => {
    if (!stats) return null;

    const { mem_total_bytes: total, mem_used_bytes: used } = stats;
    if (!available(total) || !Number.isFinite(used) || used < 0) {
      return { value: '—', hint: 'нет данных', ratio: null as number | null };
    }

    return {
      value: formatBytes(used),
      hint: `из ${formatBytes(total)}`,
      ratio: clamp01(used / total),
    };
  });

  const cpuInfo = $derived.by(() => {
    if (!stats) return null;

    const percent = stats.cpu_percent;
    if (!available(percent)) {
      return { value: '—', hint: 'нет данных', ratio: null as number | null };
    }

    return {
      value: formatPercent(percent, 100),
      hint: 'загрузка системы',
      ratio: clamp01(percent / 100),
    };
  });

  const capacityTiles = $derived.by(() => {
    if (!stats || !diskInfo || !memoryInfo || !cpuInfo) return [];

    return [
      {
        label: 'Хранилище',
        value: formatBytes(stats.storage_bytes),
        hint: 'база + медиа',
        ratio: null,
      },
      {
        label: 'Свободно на диске',
        value: diskInfo.value,
        hint: diskInfo.hint,
        ratio: diskInfo.ratio,
      },
      {
        label: 'Память сервера',
        value: memoryInfo.value,
        hint: memoryInfo.hint,
        ratio: memoryInfo.ratio,
      },
      {
        label: 'ЦП',
        value: cpuInfo.value,
        hint: cpuInfo.hint,
        ratio: cpuInfo.ratio,
      },
    ];
  });

  const storageRows = $derived.by(() => {
    if (!stats) return [];

    const total = stats.storage_bytes;
    return [
      { label: 'База данных', bytes: stats.db_size_bytes },
      { label: 'Медиа', bytes: stats.media_bytes },
      { label: 'Превью', bytes: stats.thumbs_bytes },
      { label: 'Аватары', bytes: stats.avatars_bytes },
      { label: 'Временные загрузки', bytes: stats.uploads_bytes },
    ].map((row) => ({
      label: row.label,
      value: formatBytes(row.bytes),
      share: formatPercent(row.bytes, total),
    }));
  });

  const systemRows = $derived.by(() => {
    if (!stats) return [];

    return [
      { label: 'Uptime', value: formatUptime(stats.uptime_sec) },
      { label: 'RSS процесса', value: formatBytes(stats.rss_bytes) },
      { label: 'WS-соединения', value: count(stats.ws_connections) },
      { label: 'Блобов в базе', value: count(stats.blobs_total) },
    ];
  });

  onMount(() => {
    void load();
  });
</script>

<section class="admin-page" aria-label="Статистика">
  <div class="admin-toolbar">
    <span class="admin-count admin-muted">
      {snapshotAt ? `Снимок: ${formatDateTime(snapshotAt)}` : 'Снимок на момент запроса'}
    </span>
    <button type="button" class="admin-btn-ghost" onclick={() => void load()} disabled={loading}>
      <AdminIcon name="refresh" size={14} />
      Обновить
    </button>
  </div>

  {#if loading && !stats}
    <div class="admin-tiles" aria-label="Загрузка">
      {#each Array(8) as _}
        <div class="admin-tile">
          <div class="admin-skeleton-row" style:height="12px" style:width="70px"></div>
          <div class="admin-skeleton-row" style:height="28px" style:width="120px"></div>
        </div>
      {/each}
    </div>
  {:else if error}
    <div class="admin-state" role="alert">
      <p class="admin-state-title">Не удалось загрузить статистику</p>
      <p class="admin-state-text">{error}</p>
      <button type="button" class="admin-btn-ghost" onclick={() => void load()}>Повторить</button>
    </div>
  {:else if stats}
    <div class="admin-tiles admin-stats-tiles">
      {#each topTiles as tile (tile.label)}
        <div class="admin-tile">
          <span class="admin-tile-label">{tile.label}</span>
          <span class="admin-tile-value">{tile.value}</span>
          <span class="admin-tile-hint">{tile.hint}</span>
        </div>
      {/each}
    </div>

    <div class="admin-tiles admin-stats-tiles">
      {#each capacityTiles as tile (tile.label)}
        <div class="admin-tile">
          <span class="admin-tile-label">{tile.label}</span>
          <span class="admin-tile-value">{tile.value}</span>
          {#if tile.ratio !== null}
            <div class="admin-meter" aria-hidden="true">
              <span
                class="admin-meter-fill"
                style:width={`${Math.round(tile.ratio * 100)}%`}
              ></span>
            </div>
          {/if}
          <span class="admin-tile-hint">{tile.hint}</span>
        </div>
      {/each}
    </div>

    <div class="admin-stats-blocks">
      <section class="admin-panel" aria-labelledby="admin-storage-title">
        <div class="admin-panel-head">
          <h2 class="admin-panel-title" id="admin-storage-title">Хранилище</h2>
          <span class="admin-panel-sub">{formatBytes(stats.storage_bytes)}</span>
        </div>
        <div class="admin-stat-list">
          {#each storageRows as row (row.label)}
            <div class="admin-stat-row">
              <span class="admin-stat-label">{row.label}</span>
              <span class="admin-stat-share">{row.share}</span>
              <span class="admin-stat-value">{row.value}</span>
            </div>
          {/each}
        </div>
        <div class="admin-stat-row total">
          <span class="admin-stat-label">Всего</span>
          <span class="admin-stat-share">
            {formatPercent(stats.storage_bytes, stats.storage_bytes)}
          </span>
          <span class="admin-stat-value">{formatBytes(stats.storage_bytes)}</span>
        </div>
      </section>

      <section class="admin-panel" aria-labelledby="admin-system-title">
        <div class="admin-panel-head">
          <h2 class="admin-panel-title" id="admin-system-title">Система</h2>
        </div>
        <div class="admin-stat-list">
          {#each systemRows as row (row.label)}
            <div class="admin-stat-row">
              <span class="admin-stat-label">{row.label}</span>
              <span class="admin-stat-value">{row.value}</span>
            </div>
          {/each}
        </div>
      </section>
    </div>

    <AdminMetricsCharts refreshToken={snapshotAt} />
  {/if}
</section>
