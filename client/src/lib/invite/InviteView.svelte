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
  const initials = $derived(
    (inviter?.display_name ?? '?').trim().slice(0, 2).toUpperCase() || '?',
  );
  const invalidReason = $derived.by(() => {
    if (!info) return 'Приглашение не найдено';
    if (info.used) return 'Приглашение уже использовано';
    const expired = info.expires_at !== null && info.expires_at <= Date.now();
    if (expired) return 'Срок действия приглашения истёк';
    if (!inviter) return 'Пригласивший больше недоступен';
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

  async function openChat(): Promise<void> {
    if (!inviter || opening) return;

    opening = true;
    message = '';

    try {
      await chats.loadConversations({ silent: true });
      const conversation = chats.conversations.find((item) => item.peerId === inviter.id);

      if (conversation) {
        chats.select(conversation.id);
        route.navigate('/');
        return;
      }

      message = 'Беседа с пригласившим ещё не создана. Напишите ему из списка контактов.';
    } catch (caught) {
      message = errorText(toAppError(caught));
    } finally {
      opening = false;
    }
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

  // После регистрации сразу открываем direct-беседу, созданную сервером.
  $effect(() => {
    const state = auth.state;
    if (previousAuth === 'guest' && state === 'authenticated') void openChat();
    previousAuth = state;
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
{:else if !error && info?.valid && inviter && auth.state === 'guest'}
  <Register invite={info} initialCode={route.inviteCode} />
{:else if !error && info?.valid && inviter}
  <div class="invite-screen">
    <div class="invite-column">
      <div class="invite-brand">
        <h1 class="invite-title">Приглашение</h1>
        <p class="invite-sub">Вас пригласил</p>
      </div>

      <div class="invite-card">
        <Avatar initials={initials} src={inviter.avatar_url} size={56} />
        <div class="invite-who">
          <span class="invite-name">{inviter.display_name}</span>
          {#if inviter.username}
            <span class="invite-nick">@{inviter.username}</span>
          {/if}
        </div>
      </div>

      <button type="button" class="invite-btn" disabled={opening} onclick={() => void openChat()}>
        {opening ? 'Открываем…' : 'Открыть чат'}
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

      {#if inviter}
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
