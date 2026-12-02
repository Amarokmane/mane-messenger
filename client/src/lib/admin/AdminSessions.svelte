<script lang="ts">
  import { onMount } from 'svelte';
  import { toAppError } from '../ipc';
  import { transport } from '../transport';
  import AdminIcon from './AdminIcon.svelte';
  import ConfirmModal from './ConfirmModal.svelte';
  import { adminErrorText, formatDateTime, plural, shortId } from './format';
  import type { AdminSession } from './types';

  let items = $state<AdminSession[]>([]);
  let loading = $state(true);
  let loaded = $state(false);
  let error = $state('');

  let target = $state<AdminSession | null>(null);
  let modalBusy = $state(false);
  let modalError = $state('');

  async function load(): Promise<void> {
    loading = true;
    error = '';

    try {
      const response = await transport.adminSessions();
      items = response.items;
    } catch (caught) {
      error = adminErrorText(toAppError(caught));
    } finally {
      loading = false;
      loaded = true;
    }
  }

  function sessionUser(session: AdminSession): string {
    return session.user_email ?? session.email ?? shortId(session.user_id);
  }

  function openRevoke(session: AdminSession): void {
    modalError = '';
    target = session;
  }

  function closeRevoke(): void {
    if (modalBusy) return;
    target = null;
    modalError = '';
  }

  async function confirmRevoke(password: string): Promise<void> {
    if (!target) return;

    modalBusy = true;
    modalError = '';

    try {
      await transport.adminSessionRevoke(target.id, password);
      target = null;
      await load();
    } catch (caught) {
      modalError = adminErrorText(toAppError(caught));
    } finally {
      modalBusy = false;
    }
  }

  onMount(() => {
    void load();
  });
</script>

<section class="admin-page" aria-label="Сессии">
  <div class="admin-toolbar">
    <span class="admin-count num">
      {items.length} {plural(items.length, 'активная сессия', 'активные сессии', 'активных сессий')}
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
      {#each Array(5) as _}
        <div class="admin-skeleton-row"></div>
      {/each}
    </div>
  {:else if error}
    <div class="admin-state" role="alert">
      <p class="admin-state-title">Не удалось загрузить сессии</p>
      <p class="admin-state-text">{error}</p>
      <button type="button" class="admin-btn-ghost" onclick={() => void load()}>
        Повторить
      </button>
    </div>
  {:else if items.length === 0}
    <div class="admin-state">
      <p class="admin-state-title">Активных сессий нет</p>
      <p class="admin-state-text">Все сессии истекли или были отозваны.</p>
    </div>
  {:else}
    <div class="admin-table-wrap">
      <table class="admin-table">
        <thead>
          <tr>
            <th>Пользователь</th>
            <th>Устройство</th>
            <th>IP</th>
            <th>Создана</th>
            <th>Истекает</th>
            <th></th>
          </tr>
        </thead>
        <tbody>
          {#each items as session (session.id)}
            <tr>
              <td class="admin-nowrap" title={session.id}>{sessionUser(session)}</td>
              <td>
                <span class="admin-ua admin-muted" title={session.ua ?? undefined}>
                  {session.ua || '—'}
                </span>
              </td>
              <td class="admin-mono admin-nowrap">{session.ip || '—'}</td>
              <td class="admin-nowrap">{formatDateTime(session.created_at)}</td>
              <td class="admin-nowrap">{formatDateTime(session.expires_at)}</td>
              <td>
                <div class="admin-actions">
                  <button
                    type="button"
                    class="admin-link danger"
                    onclick={() => openRevoke(session)}
                  >
                    Отозвать
                  </button>
                </div>
              </td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
  {/if}
</section>

{#if target}
  <ConfirmModal
    title="Отозвать сессию"
    description={`Сессия ${sessionUser(target)} будет завершена. Следующий запрос этой сессии получит отказ.`}
    confirmLabel="Отозвать"
    danger={true}
    busy={modalBusy}
    error={modalError}
    onconfirm={(password) => void confirmRevoke(password)}
    oncancel={closeRevoke}
  />
{/if}
