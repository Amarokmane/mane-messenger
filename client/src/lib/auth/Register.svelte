<script lang="ts">
  import { onMount } from 'svelte';
  import Avatar from '../Avatar.svelte';
  import { auth } from '../auth.svelte';
  import { errorText } from '../ipc';
  import type { InviteInfo } from '../types';

  /** Карточка пригласившего: `/invite/<code>` подставляет её над формой. */
  let {
    invite = null,
    initialCode = null,
  }: { invite?: InviteInfo | null; initialCode?: string | null } = $props();

  let email = $state('');
  let displayName = $state('');
  let password = $state('');
  let confirm = $state('');
  let code = $state(initialCode ?? '');
  const inviterInitials = $derived(
    (invite?.inviter?.display_name ?? '?').trim().slice(0, 2).toUpperCase() || '?',
  );
  const groupInitials = $derived(
    (invite?.conversation?.title ?? '?').trim().slice(0, 2).toUpperCase() || '?',
  );
  const groupMembers = $derived.by(() => {
    const count = invite?.conversation?.membersCount ?? 0;
    const mod10 = count % 10;
    const mod100 = count % 100;
    if (mod10 === 1 && mod100 !== 11) return `${count} участник`;
    if (mod10 >= 2 && mod10 <= 4 && (mod100 < 12 || mod100 > 14)) {
      return `${count} участника`;
    }
    return `${count} участников`;
  });

  let localErrors = $state<{
    email?: string;
    displayName?: string;
    password?: string;
    confirm?: string;
    code?: string;
  }>({});

  const config = $derived(auth.config);
  const codeVisible = $derived(
    !!invite ||
      (!!config &&
        (config.signup_code_required ||
          config.bootstrap_required ||
          config.registration === 'invite')),
  );
  const loading = $derived(
    auth.configLoading || (!auth.config && !auth.configError),
  );
  const closed = $derived(
    auth.config?.registration === 'closed' || auth.error?.code === 'registration_closed',
  );

  const serverCode = $derived(auth.error?.code ?? '');
  const emailServerError = $derived(
    serverCode === 'email_taken' ? 'Этот email уже зарегистрирован' : '',
  );
  const codeServerError = $derived(
    serverCode === 'invalid_signup_code'
      ? 'Неверный код'
      : serverCode === 'invalid_invite'
        ? 'Инвайт недействителен или уже использован'
        : '',
  );
  const fieldServerCodes = ['email_taken', 'invalid_signup_code', 'invalid_invite'];
  const generalError = $derived(
    auth.error && !fieldServerCodes.includes(serverCode) && serverCode !== 'registration_closed'
      ? serverCode === 'group_full'
        ? 'Группа заполнена: свободных мест нет'
        : errorText(auth.error)
      : '',
  );

  const emailError = $derived(localErrors.email || emailServerError);
  const codeError = $derived(localErrors.code || codeServerError);

  function validate(): boolean {
    const errors: typeof localErrors = {};
    const mail = email.trim();
    const name = displayName.trim();

    if (!mail) errors.email = 'Укажите email';
    else if (!/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(mail)) errors.email = 'Некорректный email';

    if (!name) errors.displayName = 'Укажите имя';
    else if (name.length > 64) errors.displayName = 'Максимум 64 символа';

    if (password.length < 10) errors.password = 'Минимум 10 символов';
    else if (password.length > 128) errors.password = 'Максимум 128 символов';

    if (password !== confirm) errors.confirm = 'Пароли не совпадают';
    if (codeVisible && !code.trim()) errors.code = 'Укажите код';

    localErrors = errors;
    return Object.keys(errors).length === 0;
  }

  function clearLocal(field: keyof typeof localErrors): void {
    if (localErrors[field]) localErrors = { ...localErrors, [field]: undefined };
    auth.clearError();
  }

  function submit(event: SubmitEvent): void {
    event.preventDefault();
    if (auth.busy) return;
    auth.clearError();
    if (!validate()) return;

    void auth.register({
      email,
      displayName,
      password,
      code: codeVisible ? code : undefined,
    });
  }

  onMount(() => {
    void auth.loadConfig();
  });
</script>

{#if loading}
  <div class="auth-screen">
    <div class="auth-column">
      <div class="auth-brand">
        <h1 class="auth-title">Mane Messenger</h1>
        <p class="auth-sub">Создание аккаунта</p>
      </div>
      <div class="auth-skeleton-block" style:height="40px"></div>
      <div class="auth-skeleton-block" style:height="40px"></div>
      <div class="auth-skeleton-block" style:height="40px"></div>
      <div class="auth-skeleton-block" style:height="40px"></div>
      <div class="auth-skeleton-block" style:height="40px"></div>
    </div>
  </div>
{:else if closed}
  <div class="auth-screen">
    <div class="auth-column">
      <div class="auth-brand">
        <h1 class="auth-title">Mane Messenger</h1>
        <p class="auth-sub">Создание аккаунта</p>
      </div>
      <p class="auth-panel">Регистрация закрыта</p>
      <button type="button" class="auth-link" onclick={() => auth.setView('login')}>
        У меня есть аккаунт
      </button>
    </div>
  </div>
{:else if auth.configError}
  <div class="auth-screen">
    <div class="auth-column">
      <div class="auth-brand">
        <h1 class="auth-title">Mane Messenger</h1>
        <p class="auth-sub">Создание аккаунта</p>
      </div>
      <p class="auth-error" role="alert">{errorText(auth.configError)}</p>
      <button type="button" class="auth-link" onclick={() => void auth.loadConfig()}>
        Повторить
      </button>
      <button type="button" class="auth-link" onclick={() => auth.setView('login')}>
        У меня есть аккаунт
      </button>
    </div>
  </div>
{:else}
  <div class="auth-screen">
    <form class="auth-column" onsubmit={submit} novalidate>
      <div class="auth-brand">
        <h1 class="auth-title">Mane Messenger</h1>
        <p class="auth-sub">Создание аккаунта</p>
      </div>

      {#if invite?.conversation}
        <div class="invite-card">
          <Avatar initials={groupInitials} src={invite.conversation.avatarUrl} size={52} />
          <div class="invite-who">
            <span class="invite-label">Приглашение в группу</span>
            <span class="invite-name">{invite.conversation.title ?? 'Группа'}</span>
            <span class="invite-nick num">{groupMembers}</span>
          </div>
        </div>
      {:else if invite?.inviter}
        <div class="invite-card">
          <Avatar initials={inviterInitials} src={invite.inviter.avatar_url} size={52} />
          <div class="invite-who">
            <span class="invite-label">Вас пригласил</span>
            <span class="invite-name">{invite.inviter.display_name}</span>
            {#if invite.inviter.username}
              <span class="invite-nick">@{invite.inviter.username}</span>
            {/if}
          </div>
        </div>
      {/if}

      <label class="auth-field">
        <span class="auth-label">Email</span>
        <input
          bind:value={email}
          class="auth-input"
          type="email"
          name="email"
          autocomplete="username"
          spellcheck="false"
          placeholder="you@example.com"
          aria-label="Email"
          aria-invalid={!!emailError}
          oninput={() => clearLocal('email')}
        />
        {#if emailError}<p class="auth-error">{emailError}</p>{/if}
      </label>

      <label class="auth-field">
        <span class="auth-label">Имя</span>
        <input
          bind:value={displayName}
          class="auth-input"
          type="text"
          name="display_name"
          autocomplete="name"
          maxlength="64"
          aria-label="Имя"
          aria-invalid={!!localErrors.displayName}
          oninput={() => clearLocal('displayName')}
        />
        {#if localErrors.displayName}
          <p class="auth-error">{localErrors.displayName}</p>
        {/if}
      </label>

      <label class="auth-field">
        <span class="auth-label">Пароль</span>
        <input
          bind:value={password}
          class="auth-input"
          type="password"
          name="new-password"
          autocomplete="new-password"
          maxlength="128"
          aria-label="Пароль"
          aria-invalid={!!localErrors.password}
          oninput={() => clearLocal('password')}
        />
        {#if localErrors.password}
          <p class="auth-error">{localErrors.password}</p>
        {/if}
      </label>

      <label class="auth-field">
        <span class="auth-label">Повторите пароль</span>
        <input
          bind:value={confirm}
          class="auth-input"
          type="password"
          name="confirm-password"
          autocomplete="new-password"
          maxlength="128"
          aria-label="Повторите пароль"
          aria-invalid={!!localErrors.confirm}
          oninput={() => clearLocal('confirm')}
        />
        {#if localErrors.confirm}
          <p class="auth-error">{localErrors.confirm}</p>
        {/if}
      </label>

      {#if codeVisible && !invite}
        <label class="auth-field">
          <span class="auth-label">Код</span>
          <input
            bind:value={code}
            class="auth-input"
            type="text"
            name="code"
            autocomplete="off"
            spellcheck="false"
            placeholder="Код приглашения"
            aria-label="Код приглашения"
            aria-invalid={!!codeError}
            oninput={() => clearLocal('code')}
          />
          {#if codeError}<p class="auth-error">{codeError}</p>{/if}
        </label>
      {/if}

      {#if (!codeVisible || invite) && codeError}
        <p class="auth-error" role="alert">{codeError}</p>
      {/if}

      {#if generalError}
        <p class="auth-error" role="alert">{generalError}</p>
      {/if}

      <button
        type="submit"
        class="auth-button"
        disabled={auth.busy || !email.trim() || !displayName.trim() || !password || !confirm}
      >
        {#if auth.busy}<span class="auth-spinner" aria-hidden="true"></span>{/if}
        Создать аккаунт
      </button>

      <button type="button" class="auth-link" onclick={() => auth.setView('login')}>
        У меня есть аккаунт
      </button>
    </form>
  </div>
{/if}

<style>
  .invite-card {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 12px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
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
</style>
