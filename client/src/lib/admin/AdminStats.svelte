<script lang="ts">
  import { onMount } from 'svelte';
  import { toAppError } from '../ipc';
  import { transport } from '../transport';
  import AdminIcon from './AdminIcon.svelte';
  import { adminErrorText, formatBytes, formatUptime } from './format';
  import type { AdminStats } from './types';

  let stats = $state<AdminStats | null>(null);
  let loading = $state(true);
  let error = $state('');

  async function load(): Promise<void> {
    loading = true;
    error = '';

    try {
      stats = await transport.adminStats();
    } catch (caught) {
      error = adminErrorText(toAppError(caught));
    } finally {
      loading = false;
    }
  }

  const tiles = $derived.by(() => {
    if (!stats) return [];

    return [
      {
        label: 'Uptime',
        value: formatUptime(stats.uptime_sec),
        hint: 'с момента запуска',
      },
      {
        label: 'Размер БД',
        value: formatBytes(stats.db_size_bytes),
        hint: 'файл базы данных',
      },
      {
        label: 'WS-соединения',
        value: stats.ws_connections.toLocaleString('ru-RU'),
        hint: 'активные сокеты',
      },
      {
        label: 'Сообщений',
        value: stats.messages_total.toLocaleString('ru-RU'),
        hint: 'всего в базе',
      },
      {
        label: 'Пользователей',
        value: stats.users_total.toLocaleString('ru-RU'),
        hint: 'аккаунтов',
      },
      {
        label: 'RSS',
        value: formatBytes(stats.rss_bytes),
        hint: 'память процесса',
      },
    ];
  });

  onMount(() => {
    void load();
  });
</script>

<section class="admin-page" aria-label="Статистика">
  <div class="admin-toolbar">
    <span class="admin-count admin-muted">Снимок на момент запроса</span>
    <button
      type="button"
      class="admin-btn-ghost"
      onclick={() => void load()}
      disabled={loading}
    >
      <AdminIcon name="refresh" size={14} />
      Обновить
    </button>
  </div>

  {#if loading && !stats}
    <div class="admin-tiles" aria-label="Загрузка">
      {#each Array(6) as _}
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
      <button type="button" class="admin-btn-ghost" onclick={() => void load()}>
        Повторить
      </button>
    </div>
  {:else}
    <div class="admin-tiles">
      {#each tiles as tile (tile.label)}
        <div class="admin-tile">
          <span class="admin-tile-label">{tile.label}</span>
          <span class="admin-tile-value">{tile.value}</span>
          <span class="admin-tile-hint">{tile.hint}</span>
        </div>
      {/each}
    </div>
  {/if}
</section>
