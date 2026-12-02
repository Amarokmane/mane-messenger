<script lang="ts">
  import { onMount } from 'svelte';
  import { toAppError } from '../ipc';
  import { transport } from '../transport';
  import AdminIcon from './AdminIcon.svelte';
  import { adminErrorText, formatDateTime } from './format';
  import type { AdminAuditEntry, AuditResult } from './types';

  const PAGE_SIZE = 50;

  let items = $state<AdminAuditEntry[]>([]);
  let hasMore = $state(false);
  let loading = $state(true);
  let loadingMore = $state(false);
  let loaded = $state(false);
  let error = $state('');

  async function load(): Promise<void> {
    loading = true;
    error = '';

    try {
      const response = await transport.adminAudit(null, PAGE_SIZE);
      items = response.items;
      hasMore = response.has_more;
    } catch (caught) {
      error = adminErrorText(toAppError(caught));
    } finally {
      loading = false;
      loaded = true;
    }
  }

  async function loadMore(): Promise<void> {
    if (loadingMore || items.length === 0) return;

    loadingMore = true;
    error = '';

    try {
      const response = await transport.adminAudit(
        items[items.length - 1].id,
        PAGE_SIZE,
      );
      items = [...items, ...response.items];
      hasMore = response.has_more;
    } catch (caught) {
      error = adminErrorText(toAppError(caught));
    } finally {
      loadingMore = false;
    }
  }

  function actor(entry: AdminAuditEntry): string {
    return entry.actor_email || entry.actor_id || '—';
  }

  function resultClass(result: AuditResult): string {
    switch (result) {
      case 'ok':
        return 'success';
      case 'denied':
        return 'warning';
      case 'failed':
        return 'danger';
    }
  }

  onMount(() => {
    void load();
  });
</script>

<section class="admin-page" aria-label="Журнал">
  <div class="admin-toolbar">
    <span class="admin-count admin-muted">
      {items.length} {items.length === 1 ? 'запись' : 'записей'}
    </span>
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

  {#if loading && !loaded}
    <div class="admin-skeleton" aria-label="Загрузка">
      {#each Array(6) as _}
        <div class="admin-skeleton-row"></div>
      {/each}
    </div>
  {:else if error && items.length === 0}
    <div class="admin-state" role="alert">
      <p class="admin-state-title">Не удалось загрузить журнал</p>
      <p class="admin-state-text">{error}</p>
      <button type="button" class="admin-btn-ghost" onclick={() => void load()}>
        Повторить
      </button>
    </div>
  {:else if items.length === 0}
    <div class="admin-state">
      <p class="admin-state-title">Журнал пуст</p>
      <p class="admin-state-text">Событий пока нет. Записи неизменяемы и не чистятся.</p>
    </div>
  {:else}
    <div class="admin-table-wrap">
      <table class="admin-table">
        <thead>
          <tr>
            <th>Время</th>
            <th>Actor</th>
            <th>Action</th>
            <th>Result</th>
            <th>Target</th>
            <th>IP</th>
          </tr>
        </thead>
        <tbody>
          {#each items as entry (entry.id)}
            <tr>
              <td class="admin-nowrap">{formatDateTime(entry.at)}</td>
              <td class="admin-nowrap" title={entry.actor_id ?? undefined}>{actor(entry)}</td>
              <td class="admin-mono admin-nowrap">{entry.action}</td>
              <td>
                <span class="admin-badge {resultClass(entry.result)}">{entry.result}</span>
              </td>
              <td class="admin-mono" title={entry.target ?? undefined}>
                {entry.target || '—'}
              </td>
              <td class="admin-mono admin-nowrap">{entry.ip || '—'}</td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>

    {#if error}
      <div class="admin-banner" role="alert">{error}</div>
    {/if}

    {#if hasMore}
      <div class="admin-toolbar" style:justify-content="center">
        <button
          type="button"
          class="admin-btn-ghost"
          onclick={() => void loadMore()}
          disabled={loadingMore}
        >
          {loadingMore ? 'Загрузка…' : 'Показать ещё'}
        </button>
      </div>
    {/if}
  {/if}
</section>
