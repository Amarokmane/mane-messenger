<script lang="ts">
  import Avatar from '../Avatar.svelte';
  import { auth } from '../auth.svelte';
  import Register from '../auth/Register.svelte';
  import { chats } from '../chats.svelte';
  import { errorText, toAppError } from '../ipc';
  import { route } from '../route.svelte';
  import { transport } from '../transport';
  import type { AppErrorBody, InviteInfo } from '../types';

  let info = $state<InviteInfo | null>(null);
  let loading = $state(true);
  let error = $state<AppErrorBody | null>(null);
  let opening = $state(false);
  let message = $state('');
  let loadedCode: string | null = null;
  let previousAuth = auth.state;

  const inviter = $derived(info?.inviter ?? null);
  const group = $derived(info?.conversation ?? null);
  const isGroup = $derived(group !== null);
  const initials = $derived(
    (inviter?.display_name ?? '?').trim().slice(0, 2).toUpperCase() || '?',
  );
  const groupInitials = $derived(
    (group?.title ?? '?').trim().slice(0, 2).toUpperCase() || '?',
  );
  const membersLabel = $derived.by(() => {
    const count = group?.membersCount ?? 0;
    const mod10 = count % 10;
    const mod100 = count % 100;
    if (mod10 === 1 && mod100 !== 11) return `${count} участник`;
    if (mod10 >= 2 && mod10 <= 4 && (mod100 < 12 || mod100 > 14)) return `${count} участника`;
    return `${count} участников`;
  });

  /** Уже есть беседа с пригласившим или группа с таким id — accept не нужен. */
  const existingConversation = $derived.by(() => {
    if (!info) return null;
    if (group) return chats.conversations.find((item) => item.id === group.id) ?? null;
    if (inviter) return chats.conversations.find((item) => item.peerId === inviter.id) ?? null;
    return null;
  });

  /** Использованный/истёкший код всё равно открывает чат, если пользователь уже участник. */
  const acceptable = $derived(
    !!info && (info.valid || (auth.state === 'authenticated' && existingConversation !== null)),
  );

  const actionLabel = $derived.by(() => {
    if (existingConversation) return isGroup ? 'Открыть группу' : 'Открыть чат';
    return isGroup ? 'Вступить в группу' : 'Начать чат';
  });

  const invalidReason = $derived.by(() => {
    if (!info) return 'Приглашение не найдено';
    if (!group && info.used) return 'Приглашение уже использовано';
    const expired = info.expires_at !== null && info.expires_at <= Date.now();
    if (expired) return 'Срок действия приглашения истёк';
    if (!group && !inviter) return 'Пригласивший больше недоступен';
    return '';
  });

  async function load(code: string): Promise<void> {
    loading = true;
    error = null;
    info = null;

    try {
      info = await transport.inviteInfo(code);
    } catch (caught) {
      error = toAppError(caught);
    } finally {
      loading = false;
    }
  }

  function acceptErrorText(caught: AppErrorBody): string {
    switch (caught.code) {
      case 'invalid_invite':
        return 'Приглашение истекло или уже использовано';
      case 'group_full':
        return 'Группа заполнена: свободных мест нет';
      case 'forbidden':
        return 'Нет прав, чтобы принять приглашение';
      case 'unauthenticated':
        return 'Войдите, чтобы принять приглашение';
      default:
        return errorText(caught);
    }
  }

  /** Открывает беседу по id; для группы — последнюю как запасной вариант. */
  async function openById(conversationId: string | null): Promise<boolean> {
    await chats.loadConversations({ silent: true });

    const conversation =
      (conversationId
        ? chats.conversations.find((item) => item.id === conversationId)
        : null) ??
      (group ? chats.conversations.find((item) => item.id === group.id) : null) ??
      (isGroup ? (chats.conversations[0] ?? null) : null);

    if (!conversation) return false;

    chats.select(conversation.id);
    route.navigate('/');
    return true;
  }

  /** После регистрации сервер уже создал direct-беседу или добавил в группу. */
  async function openChat(): Promise<void> {
    if (opening || !info) return;

    opening = true;
    message = '';

    try {
      if (await openById(null)) return;

      message = isGroup
        ? 'Группа ещё не появилась в списке. Откройте её чуть позже.'
        : 'Беседа с пригласившим ещё не создана. Напишите ему из списка контактов.';
    } catch (caught) {
      message = errorText(toAppError(caught));
    } finally {
      opening = false;
    }
  }

  /** Принимает код и открывает беседу; повторный accept безопасен. */
  async function acceptAndOpen(): Promise<void> {
    const code = route.inviteCode;
    if (!code || opening) return;

    opening = true;
    message = '';

    try {
      const conversationId = await transport.acceptInvite(code);
      if (await openById(conversationId)) return;

      message = isGroup
        ? 'Вы вступили в группу, но она ещё не появилась в списке.'
        : 'Беседа создана, но ещё не появилась в списке чатов.';
    } catch (caught) {
      message = acceptErrorText(toAppError(caught));
    } finally {
      opening = false;
    }
  }

  function openExisting(): void {
    if (!existingConversation) return;
    chats.select(existingConversation.id);
    route.navigate('/');
  }

  function handleAction(): void {
    if (opening) return;
    if (existingConversation) {
      openExisting();
      return;
    }
    void acceptAndOpen();
  }

  function continueWithout(): void {
    route.navigate('/');
    if (auth.state === 'guest') auth.setView('register');
  }

  $effect(() => {
    const code = route.inviteCode;
    if (!code || code === loadedCode) return;
    loadedCode = code;
    void load(code);
  });

  // После регистрации сразу открываем direct-беседу или группу.
  $effect(() => {
    const state = auth.state;
    if (previousAuth === 'guest' && state === 'authenticated') void openChat();
    previousAuth = state;
  });

  // Авторизованному нужно знать, уже ли он участник: кнопка «Открыть» вместо accept.
  $effect(() => {
    if (auth.state !== 'authenticated' || !info) return;
    void chats.loadConversations({ silent: true });
  });
</script>

{#if loading}
  <div class="invite-screen">
    <div class="invite-column">
      <div class="invite-brand">
        <h1 class="invite-title">Mane Messenger</h1>
        <p class="invite-sub">Проверяем приглашение…</p>
      </div>
      <div class="invite-skeleton" style:height="64px"></div>
      <div class="invite-skeleton" style:height="40px"></div>
      <div class="invite-skeleton" style:height="40px"></div>
    </div>
  </div>
{:else if !error && acceptable && (inviter || group) && auth.state === 'guest'}
  <Register invite={info} initialCode={route.inviteCode} />
{:else if !error && acceptable && (inviter || group)}
  <div class="invite-screen">
    <div class="invite-column">
      <div class="invite-brand">
        <h1 class="invite-title">Приглашение</h1>
        <p class="invite-sub">{isGroup ? 'Вас пригласили в группу' : 'Вас пригласил'}</p>
      </div>

      {#if group}
        <div class="invite-card">
          <Avatar initials={groupInitials} src={group.avatarUrl} size={56} />
          <div class="invite-who">
            <span class="invite-name">{group.title ?? 'Группа'}</span>
            <span class="invite-nick num">{membersLabel}</span>
          </div>
        </div>
      {:else if inviter}
        <div class="invite-card">
          <Avatar initials={initials} src={inviter.avatar_url} size={56} />
          <div class="invite-who">
            <span class="invite-name">{inviter.display_name}</span>
            {#if inviter.username}
              <span class="invite-nick">@{inviter.username}</span>
            {/if}
          </div>
        </div>
      {/if}

      <button type="button" class="invite-btn" disabled={opening} onclick={handleAction}>
        {opening ? 'Открываем…' : actionLabel}
      </button>

      {#if message}
        <p class="invite-note" role="status">{message}</p>
      {/if}

      <button type="button" class="invite-link" onclick={continueWithout}>
        Перейти в чаты
      </button>
    </div>
  </div>
{:else}
  <div class="invite-screen">
    <div class="invite-column">
      <div class="invite-brand">
        <h1 class="invite-title">Приглашение</h1>
        <p class="invite-sub">{error ? errorText(error) : invalidReason}</p>
      </div>

      {#if group}
        <div class="invite-card">
          <Avatar initials={groupInitials} src={group.avatarUrl} size={56} />
          <div class="invite-who">
            <span class="invite-name">{group.title ?? 'Группа'}</span>
            <span class="invite-nick num">{membersLabel}</span>
          </div>
        </div>
      {:else if inviter}
        <div class="invite-card">
          <Avatar initials={initials} src={inviter.avatar_url} size={56} />
          <div class="invite-who">
            <span class="invite-label">Вас приглашал</span>
            <span class="invite-name">{inviter.display_name}</span>
            {#if inviter.username}
              <span class="invite-nick">@{inviter.username}</span>
            {/if}
          </div>
        </div>
      {/if}

      <button type="button" class="invite-btn" onclick={continueWithout}>
        {auth.state === 'guest' ? 'Продолжить без приглашения' : 'Перейти в чаты'}
      </button>
    </div>
  </div>
{/if}

<style>
  .invite-screen {
    display: flex;
    flex: 1;
    align-items: center;
    justify-content: center;
    min-height: 100vh;
    padding: 24px;
    background: var(--bg);
  }

  .invite-column {
    display: flex;
    flex-direction: column;
    gap: 12px;
    width: 100%;
    max-width: 360px;
  }

  .invite-brand {
    margin-bottom: 8px;
  }

  .invite-title {
    margin: 0;
    font-size: 24px;
    font-weight: 700;
    letter-spacing: -0.02em;
  }

  .invite-sub {
    margin: 6px 0 0;
    color: var(--muted);
    font-size: 13px;
  }

  .invite-card {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 14px;
    border: 1px solid var(--border);
    border-radius: var(--radius-panel);
    background: var(--surface-2);
  }

  .invite-who {
    display: flex;
    flex-direction: column;
    gap: 1px;
    min-width: 0;
  }

  .invite-label {
    color: var(--muted);
    font-size: 12px;
  }

  .invite-name {
    overflow: hidden;
    color: var(--text);
    font-weight: 600;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .invite-nick {
    overflow: hidden;
    color: var(--muted);
    font-size: 12px;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .invite-btn {
    height: 38px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--text);
    color: var(--bg);
    font-size: 13px;
    font-weight: 600;
  }

  .invite-btn:disabled {
    opacity: 0.5;
  }

  .invite-note {
    margin: 0;
    color: var(--muted);
    font-size: 12px;
    line-height: 1.45;
  }

  .invite-link {
    align-self: flex-start;
    padding: 0;
    border: 0;
    background: none;
    color: var(--muted);
    font-size: 12px;
    text-decoration: underline;
  }

  .invite-skeleton {
    border-radius: var(--radius);
    background: var(--surface-2);
  }
</style>
