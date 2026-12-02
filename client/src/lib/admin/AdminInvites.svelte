<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import { auth } from '../auth.svelte';
  import { toAppError } from '../ipc';
  import { transport } from '../transport';
  import AdminIcon from './AdminIcon.svelte';
  import ConfirmModal from './ConfirmModal.svelte';
  import { adminErrorText, formatDateTime, plural, shortId } from './format';
  import type { AdminInvite } from './types';

  let items = $state<AdminInvite[]>([]);
  let loading = $state(false);
  let loaded = $state(false);
  let error = $state('');

  let showCreate = $state(false);
  let modalBusy = $state(false);
  let modalError = $state('');

  let created = $state<AdminInvite | null>(null);
  let copied = $state(false);
  let copyTimer: number | undefined;

  const registration = $derived(auth.config?.registration ?? null);

  async function load(): Promise<void> {
    loading = true;
    error = '';

    try {
      const response = await transport.adminInvites();
      items = response.items;
    } catch (caught) {
      error = adminErrorText(toAppError(caught));
    } finally {
      loading = false;
      loaded = true;
    }
  }

  async function init(): Promise<void> {
    if (!auth.config) await auth.loadConfig();
    if (auth.config?.registration === 'invite') await load();
  }

  function openCreate(): void {
    modalError = '';
    showCreate = true;
  }

  function closeCreate(): void {
    if (modalBusy) return;
    showCreate = false;
    modalError = '';
  }

  async function confirmCreate(password: string): Promise<void> {
    modalBusy = true;
    modalError = '';

    try {
      const invite = await transport.adminInviteCreate(password);
      created = invite;
      copied = false;
      showCreate = false;
      await load();
    } catch (caught) {
      modalError = adminErrorText(toAppError(caught));
    } finally {
      modalBusy = false;
    }
  }

  async function copyCode(): Promise<void> {
    if (!created) return;

    try {
      await navigator.clipboard.writeText(created.code);
      copied = true;
      if (copyTimer) window.clearTimeout(copyTimer);
      copyTimer = window.setTimeout(() => {
        copied = false;
      }, 1500);
    } catch {
      copied = false;
    }
  }

  onMount(() => {
    void init();
  });

  onDestroy(() => {
    if (copyTimer) window.clearTimeout(copyTimer);
  });
</script>

<section class="admin-page" aria-label="Инвайты">
  {#if !auth.config && !auth.configError}
    <div class="admin-skeleton" aria-label="Загрузка">
      {#each Array(4) as _}
        <div class="admin-skeleton-row"></div>
      {/each}
    </div>
  {:else if !auth.config && auth.configError}
    <div class="admin-state" role="alert">
      <p class="admin-state-title">Не удалось получить режим регистрации</p>
      <p class="admin-state-text">{adminErrorText(auth.configError)}</p>
      <button type="button" class="admin-btn-ghost" onclick={() => void init()}>
        Повторить
      </button>
    </div>
  {:else if registration !== 'invite'}
    <div class="admin-state">
      <p class="admin-state-title">Инвайты не используются</p>
      <p class="admin-state-text">
        {#if registration === 'open'}
          Регистрация открыта. Управляется переменной <code>MM_REGISTRATION</code> на сервере.
          {#if auth.config?.signup_code_required}
            Доступ ограничивает <code>MM_SIGNUP_CODE</code>.
          {/if}
        {:else}
          Регистрация закрыта. Управляется переменной <code>MM_REGISTRATION</code> на сервере.
        {/if}
      </p>
    </div>
  {:else}
    <div class="admin-toolbar">
      <span class="admin-count num">
        {items.length} {plural(items.length, 'инвайт', 'инвайта', 'инвайтов')}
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
      <button type="button" class="admin-btn" onclick={openCreate}>
        <AdminIcon name="invites" size={14} />
        Создать инвайт
      </button>
    </div>

    {#if auth.config?.bootstrap_required}
      <div class="admin-banner">
        Bootstrap-код из <code>MM_INVITE</code> действует, пока в системе нет пользователей.
        После создания первого аккаунта используется <code>MM_REGISTRATION</code>.
      </div>
    {/if}

    {#if created}
      <div class="admin-banner" role="status">
        <div>
          <div class="admin-field-label">Инвайт создан</div>
          <code class="admin-token">{created.code}</code>
          <div class="admin-muted" style:font-size="12px" style:margin-top="4px">
            {created.expires_at ? `Действует до ${formatDateTime(created.expires_at)}` : 'Бессрочный'}
          </div>
        </div>
        <button type="button" class="admin-btn-ghost" onclick={() => void copyCode()}>
          <AdminIcon name="copy" size={14} />
          {copied ? 'Скопировано' : 'Копировать'}
        </button>
        <button
          type="button"
          class="admin-link"
          onclick={() => {
            created = null;
          }}
          aria-label="Закрыть"
        >
          <AdminIcon name="close" size={16} />
        </button>
      </div>
    {/if}

    {#if loading && !loaded}
      <div class="admin-skeleton" aria-label="Загрузка">
        {#each Array(5) as _}
          <div class="admin-skeleton-row"></div>
        {/each}
      </div>
    {:else if error}
      <div class="admin-state" role="alert">
        <p class="admin-state-title">Не удалось загрузить инвайты</p>
        <p class="admin-state-text">{error}</p>
        <button type="button" class="admin-btn-ghost" onclick={() => void load()}>
          Повторить
        </button>
      </div>
    {:else if items.length === 0}
      <div class="admin-state">
        <p class="admin-state-title">Инвайтов нет</p>
        <p class="admin-state-text">Создайте инвайт, чтобы пригласить нового пользователя.</p>
      </div>
    {:else}
      <div class="admin-table-wrap">
        <table class="admin-table">
          <thead>
            <tr>
              <th>Код</th>
              <th>Создан</th>
              <th>Срок</th>
              <th>Использован</th>
            </tr>
          </thead>
          <tbody>
            {#each items as invite (invite.code)}
              <tr>
                <td class="admin-mono admin-nowrap">{invite.code}</td>
                <td class="admin-nowrap">{formatDateTime(invite.created_at)}</td>
                <td class="admin-nowrap">
                  {invite.expires_at ? formatDateTime(invite.expires_at) : 'Бессрочный'}
                </td>
                <td class="admin-nowrap">
                  {#if invite.used_at}
                    <span>{shortId(invite.used_by)}</span>
                    <span class="admin-muted"> · {formatDateTime(invite.used_at)}</span>
                  {:else}
                    <span class="admin-muted">Не использован</span>
                  {/if}
                </td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
    {/if}
  {/if}
</section>

{#if showCreate}
  <ConfirmModal
    title="Создать инвайт"
    description="Код будет действовать 7 дней. Покажите его приглашённому."
    confirmLabel="Создать"
    busy={modalBusy}
    error={modalError}
    onconfirm={(password) => void confirmCreate(password)}
    oncancel={closeCreate}
  />
{/if}
