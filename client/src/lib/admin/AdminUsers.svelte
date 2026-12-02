<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import { toAppError } from '../ipc';
  import { transport } from '../transport';
  import AdminConversation from './AdminConversation.svelte';
  import AdminIcon from './AdminIcon.svelte';
  import ConfirmModal from './ConfirmModal.svelte';
  import { adminErrorText, formatDateTime, plural, shortId } from './format';
  import type { AdminUser, ResetToken } from './types';

  type UserAction =
    | { kind: 'disable'; user: AdminUser }
    | { kind: 'enable'; user: AdminUser }
    | { kind: 'reset'; user: AdminUser }
    | { kind: 'delete'; user: AdminUser };

  let query = $state('');
  let items = $state<AdminUser[]>([]);
  let total = $state(0);
  let loading = $state(true);
  let loaded = $state(false);
  let error = $state('');

  let action = $state<UserAction | null>(null);
  let modalBusy = $state(false);
  let modalError = $state('');

  let resetResult = $state<ResetToken | null>(null);
  let copied = $state(false);
  let conversationUser = $state<AdminUser | null>(null);

  let debounceTimer: number | undefined;
  let copyTimer: number | undefined;
  let requestId = 0;

  async function load(): Promise<void> {
    const id = ++requestId;
    loading = true;
    error = '';

    try {
      const response = await transport.adminUsers(query.trim(), null, 50);

      if (id !== requestId) return;
      items = response.items;
      total = response.total;
    } catch (caught) {
      if (id !== requestId) return;
      error = adminErrorText(toAppError(caught));
    } finally {
      if (id === requestId) {
        loading = false;
        loaded = true;
      }
    }
  }

  function onQueryInput(): void {
    if (debounceTimer) window.clearTimeout(debounceTimer);
    debounceTimer = window.setTimeout(() => {
      void load();
    }, 300);
  }

  function openAction(kind: UserAction['kind'], user: AdminUser): void {
    modalError = '';
    action = { kind, user } as UserAction;
  }

  function closeAction(): void {
    if (modalBusy) return;
    action = null;
    modalError = '';
  }

  async function confirmAction(password: string, email: string): Promise<void> {
    if (!action) return;

    modalBusy = true;
    modalError = '';
    const current = action;

    try {
      if (current.kind === 'disable' || current.kind === 'enable') {
        await transport.adminUserDisable(
          current.user.id,
          current.kind === 'disable',
          password,
        );
      } else if (current.kind === 'reset') {
        const token = await transport.adminUserResetPassword(current.user.id, password);
        resetResult = token;
        copied = false;
      } else {
        await transport.adminUserDelete(current.user.id, email, password);
      }

      action = null;
      await load();
    } catch (caught) {
      modalError = adminErrorText(toAppError(caught));
    } finally {
      modalBusy = false;
    }
  }

  async function copyToken(): Promise<void> {
    if (!resetResult) return;

    try {
      await navigator.clipboard.writeText(resetResult.token);
      copied = true;
      if (copyTimer) window.clearTimeout(copyTimer);
      copyTimer = window.setTimeout(() => {
        copied = false;
      }, 1500);
    } catch {
      copied = false;
    }
  }

  function statusLabel(user: AdminUser): string {
    if (user.deleted_at) return 'Удалён';
    if (user.disabled) return 'Отключён';
    return 'Активен';
  }

  function statusClass(user: AdminUser): string {
    if (user.deleted_at) return 'muted';
    if (user.disabled) return 'warning';
    return 'success';
  }

  const modalTitle = $derived.by(() => {
    if (!action) return '';
    switch (action.kind) {
      case 'disable':
        return 'Отключить пользователя';
      case 'enable':
        return 'Включить пользователя';
      case 'reset':
        return 'Сбросить пароль';
      case 'delete':
        return 'Удалить пользователя';
    }
  });

  const modalDescription = $derived.by(() => {
    if (!action) return '';
    const email = action.user.email;
    switch (action.kind) {
      case 'disable':
        return `Новые сообщения в адрес ${email} доставляться не будут. История переписки сохранится.`;
      case 'enable':
        return `Доступ для ${email} будет восстановлен.`;
      case 'reset':
        return `Для ${email} будет выпущен новый пароль. Старый перестанет действовать.`;
      case 'delete':
        return `Аккаунт ${email} будет помечен удалённым. История переписки сохранится, новые сообщения доставляться не будут.`;
    }
  });

  const modalConfirmLabel = $derived.by(() => {
    if (!action) return 'Подтвердить';
    switch (action.kind) {
      case 'disable':
        return 'Отключить';
      case 'enable':
        return 'Включить';
      case 'reset':
        return 'Сбросить';
      case 'delete':
        return 'Удалить';
    }
  });

  onMount(() => {
    void load();
  });

  onDestroy(() => {
    if (debounceTimer) window.clearTimeout(debounceTimer);
    if (copyTimer) window.clearTimeout(copyTimer);
  });
</script>

<section class="admin-page" aria-label="Пользователи">
  <div class="admin-toolbar">
    <label class="admin-search">
      <AdminIcon name="search" size={16} />
      <input
        class="admin-input"
        type="search"
        bind:value={query}
        oninput={onQueryInput}
        placeholder="Поиск по email или имени"
        aria-label="Поиск пользователей"
        spellcheck="false"
      />
    </label>

    <span class="admin-count num">
      {total} {plural(total, 'пользователь', 'пользователя', 'пользователей')}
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

  {#if resetResult}
    <div class="admin-banner" role="status">
      <div>
        <div class="admin-field-label">Новый пароль</div>
        <code class="admin-token">{resetResult.token}</code>
        <div class="admin-muted" style:font-size="12px" style:margin-top="4px">
          Действует до {formatDateTime(resetResult.expires_at)}
        </div>
      </div>
      <button type="button" class="admin-btn-ghost" onclick={() => void copyToken()}>
        <AdminIcon name="copy" size={14} />
        {copied ? 'Скопировано' : 'Копировать'}
      </button>
      <button
        type="button"
        class="admin-link"
        onclick={() => {
          resetResult = null;
        }}
        aria-label="Закрыть"
      >
        <AdminIcon name="close" size={16} />
      </button>
    </div>
  {/if}

  {#if loading && !loaded}
    <div class="admin-skeleton" aria-label="Загрузка">
      {#each Array(6) as _}
        <div class="admin-skeleton-row"></div>
      {/each}
    </div>
  {:else if error}
    <div class="admin-state" role="alert">
      <p class="admin-state-title">Не удалось загрузить пользователей</p>
      <p class="admin-state-text">{error}</p>
      <button type="button" class="admin-btn-ghost" onclick={() => void load()}>
        Повторить
      </button>
    </div>
  {:else if items.length === 0}
    <div class="admin-state">
      {#if query.trim()}
        <p class="admin-state-title">Ничего не найдено</p>
        <p class="admin-state-text">По запросу «{query.trim()}» пользователей нет.</p>
      {:else}
        <p class="admin-state-title">Пользователей нет</p>
        <p class="admin-state-text">
          Первый администратор создаётся bootstrap-инвайтом из <code>MM_INVITE</code>.
          После первого аккаунта действует режим <code>MM_REGISTRATION</code>.
        </p>
      {/if}
    </div>
  {:else}
    <div class="admin-table-wrap">
      <table class="admin-table">
        <thead>
          <tr>
            <th>Email</th>
            <th>Имя</th>
            <th>Роль</th>
            <th>Статус</th>
            <th class="num">Сообщений</th>
            <th>Последний вход</th>
            <th></th>
          </tr>
        </thead>
        <tbody>
          {#each items as user (user.id)}
            <tr>
              <td>
                <div title={user.id}>{user.email}</div>
                <div class="admin-mono admin-muted" title={user.id}>{shortId(user.id)}</div>
              </td>
              <td>{user.display_name || '—'}</td>
              <td class="admin-nowrap">{user.role === 'admin' ? 'Админ' : 'Пользователь'}</td>
              <td>
                <span class="admin-badge {statusClass(user)}">{statusLabel(user)}</span>
              </td>
              <td class="num">{user.messages_count}</td>
              <td class="admin-nowrap">{formatDateTime(user.last_seen)}</td>
              <td>
                <div class="admin-actions">
                  <button
                    type="button"
                    class="admin-link"
                    onclick={() => {
                      conversationUser = user;
                    }}
                  >
                    Переписка
                  </button>
                  {#if user.deleted_at}
                    <span class="admin-muted">—</span>
                  {:else}
                    {#if user.disabled}
                      <button
                        type="button"
                        class="admin-link"
                        onclick={() => openAction('enable', user)}
                      >
                        Включить
                      </button>
                    {:else}
                      <button
                        type="button"
                        class="admin-link"
                        onclick={() => openAction('disable', user)}
                      >
                        Отключить
                      </button>
                    {/if}
                    <button
                      type="button"
                      class="admin-link"
                      onclick={() => openAction('reset', user)}
                    >
                      Сбросить пароль
                    </button>
                    <button
                      type="button"
                      class="admin-link danger"
                      onclick={() => openAction('delete', user)}
                    >
                      Удалить
                    </button>
                  {/if}
                </div>
              </td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
  {/if}
</section>

{#if action}
  <ConfirmModal
    title={modalTitle}
    description={modalDescription}
    confirmLabel={modalConfirmLabel}
    danger={action.kind === 'delete'}
    requireEmail={action.kind === 'delete'}
    emailPlaceholder={action.user.email}
    busy={modalBusy}
    error={modalError}
    onconfirm={confirmAction}
    oncancel={closeAction}
  />
{/if}

{#if conversationUser}
  <AdminConversation
    user={conversationUser}
    onclose={() => {
      conversationUser = null;
    }}
  />
{/if}

<style>
  .admin-actions {
    flex-wrap: wrap;
  }
</style>
