<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import Avatar from '../Avatar.svelte';
  import Icon from '../Icon.svelte';
  import { auth } from '../auth.svelte';
  import { prepareAvatar } from '../avatar-image';
  import { chats } from '../chats.svelte';
  import { errorText, toAppError } from '../ipc';
  import { transport } from '../transport';
  import { formatDate, formatTime } from '../time';
  import type { AppErrorBody, AuthSession, ContactCodeView } from '../types';
  import InviteDialog from './InviteDialog.svelte';

  const user = $derived(auth.user);
  const initials = $derived(initialsOf(user?.display_name ?? ''));
  const nick = $derived((user?.username ?? '').trim());
  const roleLabel = $derived(user?.role === 'admin' ? 'Администратор' : 'Пользователь');
  const lastSeen = $derived(
    user?.last_seen ? `${formatDate(user.last_seen)}, ${formatTime(user.last_seen)}` : '—',
  );

  let inviteOpen = $state(false);
  let share = $state<ContactCodeView | null>(null);
  let shareBusy = $state(false);
  let shareError = $state<AppErrorBody | null>(null);
  let copied = $state(false);
  let now = $state(Date.now());
  let timer: number | null = null;

  let fileInput = $state<HTMLInputElement | null>(null);
  let avatarOverride = $state<string | null>(null);
  const avatarUrl = $derived(avatarOverride ?? user?.avatar_url ?? null);
  let avatarPreview = $state<string | null>(null);
  let avatarBytes = $state<Uint8Array | null>(null);
  let avatarType = $state('');
  let avatarBusy = $state(false);
  let avatarPreparing = $state(false);
  let avatarError = $state<string | null>(null);

  let sessions = $state<AuthSession[]>([]);
  let sessionsLoading = $state(true);
  let sessionsError = $state<string | null>(null);
  let revokingId = $state<string | null>(null);
  let revokeAllBusy = $state(false);

  let passwordOpen = $state(false);
  let currentPassword = $state('');
  let newPassword = $state('');
  let repeatPassword = $state('');
  let passwordBusy = $state(false);
  let passwordError = $state<string | null>(null);
  let currentError = $state<string | null>(null);

  let toast = $state<string | null>(null);
  let toastTimer: number | null = null;

  let username = $state('');
  let usernameBusy = $state(false);
  let usernameError = $state<string | null>(null);
  let nickEditing = $state(false);

  let displayName = $state('');
  let displayNameError = $state<string | null>(null);

  const displayNameTrimmed = $derived(displayName.trim());
  const displayNameChanged = $derived(displayNameTrimmed !== (user?.display_name ?? ''));
  const displayNameValid = $derived(
    displayNameTrimmed.length >= 1 && displayNameTrimmed.length <= 64,
  );

  const usernameNormalized = $derived(username.trim().replace(/^@/, '').toLowerCase());
  const usernameValid = $derived(/^[a-z0-9_]{3,24}$/.test(usernameNormalized));

  $effect(() => {
    username = user?.username ?? '';
    displayName = user?.display_name ?? '';
  });

  async function saveDisplayName(): Promise<void> {
    if (usernameBusy) return;
    displayNameError = null;

    if (!displayNameValid) {
      displayNameError = '1–64 символа';
      return;
    }
    if (!displayNameChanged) return;

    const previous = auth.user;
    usernameBusy = true;

    try {
      const updated = await transport.updateMe({ displayName: displayNameTrimmed });
      // Сервер мог не вернуть ник — прежнее значение не теряем.
      auth.user = { ...updated, username: updated.username ?? previous?.username ?? null };
      displayName = updated.display_name;
      showToast('Имя сохранено');
    } catch (error) {
      const body = toAppError(error);

      if (body.code === 'validation_failed') {
        displayNameError = '1–64 символа';
      } else {
        displayNameError = errorText(body);
      }
    } finally {
      usernameBusy = false;
    }
  }

  function openNickEditor(): void {
    username = nick;
    usernameError = null;
    nickEditing = true;
  }

  function cancelNickEditor(): void {
    username = nick;
    usernameError = null;
    nickEditing = false;
  }

  async function saveNick(): Promise<void> {
    if (usernameBusy) return;
    usernameError = null;

    if (!usernameValid) {
      usernameError = '3–24 символа: латиница, цифры, подчёркивание';
      return;
    }
    if (usernameNormalized === nick) {
      nickEditing = false;
      return;
    }

    const previous = auth.user;
    usernameBusy = true;

    try {
      const updated = await transport.updateMe({ username: usernameNormalized });

      if (!updated.username) {
        // Контракт: пустой ник — не подтверждение смены. Не очищаем поле.
        auth.user = { ...updated, username: previous?.username ?? null };
        username = nick;
        usernameError = 'Сервер не сохранил ник — попробуйте ещё раз';
        showToast('Сервер не сохранил ник — попробуйте ещё раз');
        return;
      }

      auth.user = updated;
      displayName = updated.display_name;
      username = updated.username;
      nickEditing = false;
      showToast('Ник сохранён');
    } catch (error) {
      const body = toAppError(error);

      if (body.code === 'username_taken') {
        usernameError = 'Этот ник уже занят';
        showToast('Этот ник уже занят');
      } else if (body.code === 'validation_failed') {
        usernameError = '3–24 символа: латиница, цифры, подчёркивание';
      } else {
        usernameError = errorText(body);
        showToast(usernameError);
      }
    } finally {
      usernameBusy = false;
    }
  }

  const passwordValid = $derived(
    currentPassword.length > 0 &&
      newPassword.length >= 10 &&
      newPassword.length <= 128 &&
      newPassword === repeatPassword,
  );

  const remaining = $derived(share ? Math.max(0, share.expires_at - now) : 0);
  const remainingText = $derived(remainingTextOf(remaining));
  const expired = $derived(share !== null && remaining <= 0);

  function initialsOf(name: string): string {
    return name
      .split(/\s+/)
      .filter(Boolean)
      .slice(0, 2)
      .map((part) => Array.from(part)[0]?.toUpperCase() ?? '')
      .join('');
  }

  function remainingTextOf(ms: number): string {
    const total = Math.floor(ms / 1000);
    const hours = Math.floor(total / 3600);
    const minutes = Math.floor((total % 3600) / 60);
    const seconds = total % 60;

    if (hours > 0) return `${hours} ч ${minutes} мин`;
    if (minutes > 0) return `${minutes} мин ${seconds} с`;
    return `${seconds} с`;
  }

  async function shareCode(): Promise<void> {
    if (shareBusy) return;

    shareBusy = true;
    shareError = null;
    copied = false;

    try {
      share = await transport.createContactCode();
      now = Date.now();
      startTimer();
    } catch (error) {
      shareError = toAppError(error);
    } finally {
      shareBusy = false;
    }
  }

  async function copyCode(): Promise<void> {
    if (!share) return;

    try {
      await navigator.clipboard.writeText(share.code);
      copied = true;
      window.setTimeout(() => {
        copied = false;
      }, 1500);
    } catch {
      copied = false;
    }
  }

  function pickAvatar(): void {
    if (avatarBusy || avatarPreparing) return;
    avatarError = null;
    fileInput?.click();
  }

  function clearPreview(): void {
    if (avatarPreview) URL.revokeObjectURL(avatarPreview);
    avatarPreview = null;
    avatarBytes = null;
    avatarType = '';
  }

  async function onFileChange(event: Event): Promise<void> {
    const input = event.currentTarget as HTMLInputElement;
    const file = input.files?.[0] ?? null;
    input.value = '';
    if (!file) return;
    if (avatarPreparing) return;

    avatarError = null;
    avatarPreparing = true;

    try {
      const prepared = await prepareAvatar(file);

      if ('error' in prepared) {
        avatarError = prepared.error;
        return;
      }

      clearPreview();
      avatarBytes = new Uint8Array(await prepared.blob.arrayBuffer());
      avatarType = prepared.type;
      avatarPreview = URL.createObjectURL(prepared.blob);
    } finally {
      avatarPreparing = false;
    }
  }

  async function saveAvatar(): Promise<void> {
    if (!avatarBytes || !avatarType || avatarBusy) return;

    avatarBusy = true;
    avatarError = null;

    try {
      const uploaded = await transport.uploadAvatar(avatarBytes, avatarType);
      const url = uploaded ?? '/api/v1/me/avatar';
      avatarOverride = `${url}${url.includes('?') ? '&' : '?'}v=${Date.now()}`;
      auth.setAvatar(avatarOverride);
      clearPreview();
      await chats.loadConversations();
    } catch (error) {
      avatarError = errorText(toAppError(error));
    } finally {
      avatarBusy = false;
    }
  }

  function startTimer(): void {
    stopTimer();
    timer = window.setInterval(() => {
      now = Date.now();
    }, 1000);
  }

  function stopTimer(): void {
    if (timer !== null) {
      window.clearInterval(timer);
      timer = null;
    }
  }

  function showToast(text: string): void {
    toast = text;
    if (toastTimer) window.clearTimeout(toastTimer);
    toastTimer = window.setTimeout(() => {
      toast = null;
      toastTimer = null;
    }, 3000);
  }

  async function loadSessions(): Promise<void> {    sessionsLoading = true;
    sessionsError = null;

    try {
      sessions = await transport.authSessions();
    } catch (error) {
      sessions = [];
      sessionsError = errorText(toAppError(error));
    } finally {
      sessionsLoading = false;
    }
  }

  /** M23: понятное имя устройства; сессии до v16 — без device_name. */
  function sessionDevice(session: AuthSession): string {
    return session.device_name?.trim() || 'Неизвестное устройство';
  }

  async function revokeSession(session: AuthSession): Promise<void> {
    if (session.current || revokingId) return;

    revokingId = session.id;
    sessionsError = null;

    try {
      await transport.authSessionRevoke(session.id);
      await loadSessions();
      showToast('Сессия завершена');
    } catch (error) {
      sessionsError = errorText(toAppError(error));
    } finally {
      revokingId = null;
    }
  }

  async function logoutEverywhere(): Promise<void> {
    if (revokeAllBusy) return;

    revokeAllBusy = true;
    sessionsError = null;

    try {
      const list = await transport.authSessions();

      for (const session of list) {
        if (session.current) continue;
        await transport.authSessionRevoke(session.id);
      }

      auth.user = await transport.authMe();
      await loadSessions();
      showToast('Остальные устройства вышли');
    } catch (error) {
      sessionsError = errorText(toAppError(error));
    } finally {
      revokeAllBusy = false;
    }
  }

  function togglePassword(): void {
    passwordOpen = !passwordOpen;
    passwordError = null;
    currentError = null;
  }

  function closePassword(): void {
    if (passwordBusy) return;
    passwordOpen = false;
    currentPassword = '';
    newPassword = '';
    repeatPassword = '';
    passwordError = null;
    currentError = null;
  }

  async function changePassword(): Promise<void> {
    if (!passwordValid || passwordBusy) return;

    passwordBusy = true;
    passwordError = null;
    currentError = null;

    try {
      await transport.authPasswordChange(currentPassword, newPassword);
      showToast('Пароль изменён');
      passwordBusy = false;
      closePassword();
      await loadSessions();
    } catch (error) {
      const failure = toAppError(error);

      if (failure.code === 'invalid_password') {
        currentError = errorText(failure);
      } else {
        passwordError = errorText(failure);
      }
    } finally {
      passwordBusy = false;
    }
  }

  onMount(() => void loadSessions());

  onDestroy(() => {
    stopTimer();
    clearPreview();
    if (toastTimer) window.clearTimeout(toastTimer);
  });
</script>

<section class="page scroll-area" aria-label="Профиль">
  <div class="column">
    <header class="page-head">
      <h1>Профиль</h1>
      <p>Аккаунт и активные устройства</p>
    </header>

    {#if user}
      <article class="card">
        <div class="identity">
          <button
            type="button"
            class="avatar-btn"
            title="Изменить фото"
            aria-label="Изменить фото профиля"
            onclick={pickAvatar}
          >
            <Avatar initials={initials} size={64} src={avatarPreview ?? avatarUrl} />
            <span class="avatar-badge" aria-hidden="true">
              <Icon name="plus" size={10} />
            </span>
          </button>

          <div class="who">
            <div class="name-row">
              <h2 title={user.display_name}>{user.display_name}</h2>
            </div>
            <p class="email" title={user.email}>{user.email}</p>
            {#if nick}
              <p class="handle" title="Публичный ник">@{nick}</p>
            {/if}
            <span class="role">{roleLabel}</span>
          </div>
        </div>

        <input
          bind:this={fileInput}
          class="file-input"
          type="file"
          accept="image/png,image/jpeg"
          aria-hidden="true"
          tabindex="-1"
          onchange={(event) => void onFileChange(event)}
        />

        <div class="identity-actions">
          <button type="button" class="btn" onclick={pickAvatar}>Изменить фото</button>
          <button
            type="button"
            class="btn"
            aria-expanded={passwordOpen}
            onclick={togglePassword}
          >
            Сменить пароль
          </button>
          <button type="button" class="btn" disabled={shareBusy} onclick={() => void shareCode()}>
            {shareBusy ? 'Готовим код…' : 'Поделиться кодом'}
          </button>
          <button type="button" class="btn" onclick={() => (inviteOpen = true)}>
            Пригласить друга
          </button>
          <button type="button" class="btn danger" onclick={() => void auth.logout()}>
            Выйти
          </button>
        </div>

        {#if avatarError}
          <p class="avatar-error" role="alert">{avatarError}</p>
        {/if}

        <form
          class="nick"
          onsubmit={(event) => {
            event.preventDefault();
            void saveDisplayName();
          }}
        >
          <label class="field">
            <span class="field-label">Отображаемое имя</span>
            <span class="nick-input" class:invalid={displayNameError !== null}>
              <input
                class="field-input nick-field"
                type="text"
                autocomplete="name"
                maxlength="64"
                placeholder="Как вас зовут"
                bind:value={displayName}
              />
            </span>
            <span class="password-hint">Видно собеседникам, 1–64 символа</span>
            {#if displayNameError}
              <span class="field-error">{displayNameError}</span>
            {/if}
          </label>
          <div class="nick-actions">
            <button type="submit" class="btn" disabled={!displayNameChanged || usernameBusy}>
              {usernameBusy ? 'Сохраняем…' : 'Сохранить'}
            </button>
          </div>
        </form>

        <div class="nick-block">
          <div class="nick-head">
            <div class="nick-info">
              <span class="field-label">Публичный ник</span>
              <span class="nick-value" class:unset={!nick}>{nick ? `@${nick}` : 'не задан'}</span>
            </div>
            {#if !nickEditing}
              <button type="button" class="btn" onclick={openNickEditor}>
                {nick ? 'Сменить' : 'Добавить'}
              </button>
            {/if}
          </div>

          {#if nickEditing}
            <form
              class="nick-edit"
              onsubmit={(event) => {
                event.preventDefault();
                void saveNick();
              }}
            >
              <label class="field">
                <span class="field-label">Новый ник</span>
                <span class="nick-input" class:invalid={usernameError !== null}>
                  <span class="nick-at" aria-hidden="true">@</span>
                  <input
                    class="field-input nick-field"
                    type="text"
                    autocomplete="off"
                    autocapitalize="none"
                    spellcheck="false"
                    maxlength="24"
                    placeholder="nickname"
                    aria-label="Публичный ник"
                    bind:value={username}
                  />
                </span>
                <span class="password-hint">3–24 символа, латиница, цифры, подчёркивание</span>
                {#if usernameError}
                  <span class="field-error" role="alert">{usernameError}</span>
                {/if}
              </label>
              <div class="nick-actions">
                <button type="submit" class="btn" disabled={usernameBusy}>
                  {usernameBusy ? 'Сохраняем…' : 'Сохранить'}
                </button>
                <button
                  type="button"
                  class="btn"
                  disabled={usernameBusy}
                  onclick={cancelNickEditor}
                >
                  Отмена
                </button>
              </div>
            </form>
          {/if}
        </div>

        {#if passwordOpen}
          <form
            class="password"
            onsubmit={(event) => {
              event.preventDefault();
              void changePassword();
            }}
          >
            <label class="field">
              <span class="field-label">Текущий пароль</span>
              <input
                class="field-input"
                type="password"
                autocomplete="current-password"
                bind:value={currentPassword}
              />
              {#if currentError}
                <span class="field-error">{currentError}</span>
              {/if}
            </label>

            <label class="field">
              <span class="field-label">Новый пароль</span>
              <input
                class="field-input"
                type="password"
                autocomplete="new-password"
                bind:value={newPassword}
              />
            </label>

            <label class="field">
              <span class="field-label">Повторите новый пароль</span>
              <input
                class="field-input"
                type="password"
                autocomplete="new-password"
                bind:value={repeatPassword}
              />
            </label>

            <p class="password-hint">От 10 до 128 символов.</p>

            {#if passwordError}
              <p class="field-error" role="alert">{passwordError}</p>
            {/if}

            <div class="password-actions">
              <button type="submit" class="btn" disabled={!passwordValid || passwordBusy}>
                {passwordBusy ? 'Сохраняем…' : 'Сохранить'}
              </button>
              <button type="button" class="btn" disabled={passwordBusy} onclick={closePassword}>
                Отмена
              </button>
            </div>
          </form>
        {/if}

        {#if avatarPreview}
          <div class="avatar-preview">
            <span class="preview-label">Предпросмотр</span>
            <div class="preview-row">
              <img class="preview-photo" src={avatarPreview} alt="Новый аватар" />
              <div class="preview-actions">
                <button
                  type="button"
                  class="btn"
                  disabled={avatarBusy}
                  onclick={() => void saveAvatar()}
                >
                  {avatarBusy ? 'Сохраняем…' : 'Сохранить'}
                </button>
                <button
                  type="button"
                  class="btn"
                  disabled={avatarBusy}
                  onclick={clearPreview}
                >
                  Отмена
                </button>
              </div>
            </div>
            <p class="preview-hint">PNG или JPEG, до 2 МБ.</p>
          </div>
        {/if}

        {#if shareError}
          <p class="share-error">{errorText(shareError)}</p>
        {/if}

        {#if share}
          <div class="share">
            <span class="share-label">Код для добавления в контакты</span>
            <div class="share-row">
              <code class="share-code">{share.code}</code>
              <button type="button" class="copy" onclick={() => void copyCode()}>
                <Icon name="copy" size={14} />
                {copied ? 'Скопировано' : 'Копировать'}
              </button>
            </div>
            <p class="share-hint">
              {#if expired}
                Код истёк — создайте новый.
              {:else}
                Действует ещё {remainingText}
              {/if}
            </p>
          </div>
        {/if}

        <div class="facts">
          <div class="fact">
            <span class="fact-label">Дата регистрации</span>
            <span class="fact-value num">{formatDate(user.created_at)}</span>
          </div>
          <div class="fact">
            <span class="fact-label">Последний вход</span>
            <span class="fact-value num">{lastSeen}</span>
          </div>
        </div>
      </article>
    {/if}

    <section class="sessions" aria-label="Активные сессии">
      <div class="sessions-head">
        <h2 class="section-label">Активные сессии</h2>
        <button
          type="button"
          class="btn danger"
          disabled={revokeAllBusy || sessionsLoading}
          onclick={() => void logoutEverywhere()}
        >
          {revokeAllBusy ? 'Отзываем…' : 'Выйти везде'}
        </button>
      </div>

      {#if sessionsLoading}
        <p class="sessions-note">Загрузка…</p>
      {:else if sessionsError}
        <p class="sessions-error" role="alert">{sessionsError}</p>
      {:else if sessions.length === 0}
        <p class="sessions-note">Активных сессий нет.</p>
      {:else}
        <ul class="session-list">
          {#each sessions as session (session.id)}
            <li class="session">
              <div class="session-main">
                <div class="session-line">
                  <span class="session-ua">{sessionDevice(session)}</span>
                  {#if session.current}
                    <span class="session-badge">Это устройство</span>
                  {/if}
                </div>
                <div class="session-meta num">
                  <span>{session.ip ? `@${session.ip}` : '—'}</span>
                  <span>вход {formatDate(session.created_at)}, {formatTime(session.created_at)}</span>
                  <span>истекает {formatDate(session.expires_at)}, {formatTime(session.expires_at)}</span>
                </div>
                {#if session.ua && session.device_name}
                  <div class="session-meta">{session.ua}</div>
                {/if}
              </div>
              <button
                type="button"
                class="btn danger session-revoke"
                disabled={session.current || revokingId !== null}
                title={session.current ? 'Текущую сессию отозвать нельзя' : 'Отозвать сессию'}
                onclick={() => void revokeSession(session)}
              >
                {revokingId === session.id ? 'Завершаем…' : 'Завершить'}
              </button>
            </li>
          {/each}
        </ul>
      {/if}
    </section>
  </div>

  {#if inviteOpen}
    <InviteDialog onclose={() => (inviteOpen = false)} />
  {/if}

  {#if toast}
    <div class="toast" role="status">{toast}</div>
  {/if}
</section>

<style>
  .page {
    flex: 1;
    min-width: 0;
    overflow-y: auto;
    background: var(--bg);
  }

  .column {
    display: flex;
    flex-direction: column;
    gap: 20px;
    max-width: 720px;
    margin: 0 auto;
    padding: 24px 32px 32px;
  }

  .page-head h1 {
    margin: 0;
    font-size: 20px;
    font-weight: 600;
    letter-spacing: -0.01em;
    line-height: 1.3;
  }

  .page-head p {
    margin: 2px 0 0;
    color: var(--muted);
    font-size: 13px;
  }

  .card {
    padding: 24px;
    border: 1px solid var(--border);
    border-radius: var(--radius-card);
    background: var(--surface);
  }

  .identity {
    display: flex;
    align-items: center;
    gap: 16px;
    min-width: 0;
  }

  .avatar-btn {
    position: relative;
    display: inline-flex;
    flex: none;
    padding: 0;
    border: 0;
    border-radius: 999px;
    background: none;
    cursor: pointer;
  }

  .avatar-btn:hover .avatar-badge,
  .avatar-btn:focus-visible .avatar-badge {
    border-color: var(--muted);
    color: var(--text);
  }

  .avatar-badge {
    position: absolute;
    right: -2px;
    bottom: -2px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 20px;
    height: 20px;
    border: 1px solid var(--border);
    border-radius: 999px;
    background: var(--surface-2);
    color: var(--muted);
    transition:
      border-color var(--t) var(--ease),
      color var(--t) var(--ease);
  }

  .file-input {
    display: none;
  }

  .who {
    display: flex;
    flex: 1;
    flex-direction: column;
    align-items: flex-start;
    gap: 4px;
    min-width: 0;
  }

  .who h2 {
    max-width: 100%;
    margin: 0;
    overflow: hidden;
    font-size: 20px;
    font-weight: 600;
    letter-spacing: -0.01em;
    line-height: 1.3;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .name-row {
    display: flex;
    align-items: baseline;
    gap: 8px;
    max-width: 100%;
    min-width: 0;
  }

  .handle {
    margin: 0;
    overflow: hidden;
    color: color-mix(in srgb, var(--accent) 55%, var(--muted));
    font-family: var(--mono);
    font-size: 13px;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .email {
    max-width: 100%;
    margin: 0;
    overflow: hidden;
    color: var(--muted);
    font-size: 13px;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .role {
    padding: 2px 8px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    color: var(--muted);
    font-size: 12px;
    font-weight: 500;
    line-height: 1.3;
  }

  .identity-actions {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    margin-top: 16px;
  }

  .avatar-error {
    margin: 12px 0 0;
    color: var(--danger);
    font-size: 12px;
  }

  .nick {
    display: flex;
    flex-direction: column;
    gap: 10px;
    margin-top: 16px;
    padding: 16px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface-2);
  }

  .nick-input {
    display: flex;
    align-items: center;
    height: 34px;
    padding: 0 10px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
  }

  .nick-input:focus-within {
    border-color: var(--accent);
  }

  .nick-input.invalid {
    border-color: var(--danger);
  }

  .nick-at {
    color: var(--muted);
    font-family: var(--mono);
    font-size: 13px;
  }

  .nick-input .nick-field {
    flex: 1;
    min-width: 0;
    height: 32px;
    padding: 0 4px;
    border: 0;
    border-radius: 0;
    background: transparent;
    font-family: var(--mono);
  }

  .nick-input .nick-field:focus {
    border-color: transparent;
    outline: none;
  }

  .nick-actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }

  .nick-block {
    display: flex;
    flex-direction: column;
    gap: 12px;
    margin-top: 12px;
    padding: 14px 16px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface-2);
  }

  .nick-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    min-width: 0;
  }

  .nick-info {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }

  .nick-value {
    overflow: hidden;
    color: var(--text);
    font-family: var(--mono);
    font-size: 14px;
    font-weight: 500;
    line-height: 1.35;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .nick-value.unset {
    color: var(--muted);
    font-family: inherit;
    font-weight: 400;
  }

  .nick-edit {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding-top: 12px;
    border-top: 1px solid color-mix(in srgb, var(--border) 70%, transparent);
  }

  .nick-edit .nick-actions {
    justify-content: flex-start;
  }

  .avatar-preview {
    display: flex;
    flex-direction: column;
    gap: 8px;
    margin-top: 16px;
    padding: 12px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface-2);
  }

  .preview-label {
    color: var(--muted);
    font-size: 12px;
    font-weight: 500;
  }

  .preview-row {
    display: flex;
    align-items: center;
    gap: 12px;
  }

  .preview-photo {
    flex: none;
    width: 64px;
    height: 64px;
    border: 1px solid var(--border);
    border-radius: 999px;
    object-fit: cover;
  }

  .preview-actions {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }

  .preview-hint {
    margin: 0;
    color: var(--muted);
    font-size: 12px;
  }

  .btn {
    flex: none;
    height: 32px;
    padding: 0 12px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface-2);
    color: var(--text);
    font-size: 14px;
    font-weight: 500;
    transition: border-color var(--t) var(--ease);
  }

  .btn:hover {
    border-color: var(--muted);
  }

  .btn.danger {
    border-color: color-mix(in srgb, var(--danger) 45%, transparent);
    color: var(--danger);
  }

  .btn:disabled {
    opacity: 0.5;
    cursor: default;
  }

  .btn:disabled:hover {
    border-color: var(--border);
  }

  .share-error {
    margin: 12px 0 0;
    color: var(--danger);
    font-size: 12px;
  }

  .share {
    display: flex;
    flex-direction: column;
    gap: 8px;
    margin-top: 16px;
    padding: 12px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface-2);
  }

  .share-label {
    color: var(--muted);
    font-size: 12px;
    font-weight: 500;
  }

  .share-row {
    display: flex;
    align-items: center;
    gap: 12px;
  }

  .share-code {
    flex: 1;
    color: var(--text);
    font-family: var(--mono);
    font-size: 28px;
    font-weight: 600;
    letter-spacing: 0.24em;
    line-height: 1.2;
  }

  .copy {
    display: inline-flex;
    flex: none;
    align-items: center;
    gap: 6px;
    height: 30px;
    padding: 0 10px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
    color: var(--text);
    font-size: 12px;
    font-weight: 500;
  }

  .copy:hover {
    border-color: var(--muted);
  }

  .share-hint {
    margin: 0;
    color: var(--muted);
    font-size: 12px;
  }

  .facts {
    display: flex;
    flex-direction: column;
    margin-top: 20px;
    border-top: 1px solid var(--border);
  }

  .fact {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
    height: var(--row-settings);
  }

  .fact-label {
    font-size: 14px;
  }

  .fact-value {
    color: var(--muted);
    font-size: 13px;
  }

  .sessions {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .sessions-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
    padding: 0 2px;
  }

  .sessions-error {
    margin: 0;
    padding: 8px 0 12px;
    color: var(--danger);
    font-size: 13px;
  }

  .sessions-note {
    margin: 0;
    padding: 8px 0 12px;
    color: var(--muted);
    font-size: 13px;
  }

  .session-list {
    display: flex;
    flex-direction: column;
    gap: 8px;
    margin: 0;
    padding: 0;
    list-style: none;
  }

  .session {
    display: flex;
    align-items: center;
    gap: 16px;
    min-height: var(--row-session);
    padding: 10px 14px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
  }

  .session-main {
    display: flex;
    flex: 1;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }

  .session-line {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
    min-width: 0;
  }

  .session-ua {
    overflow: hidden;
    font-size: 13px;
    font-weight: 500;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .session-badge {
    padding: 1px 8px;
    border: 1px solid color-mix(in srgb, var(--accent) 40%, transparent);
    border-radius: var(--radius);
    color: var(--accent);
    font-size: 11px;
    font-weight: 500;
    line-height: 1.4;
    white-space: nowrap;
  }

  .session-meta {
    display: flex;
    flex-wrap: wrap;
    gap: 4px 12px;
    color: var(--muted);
    font-size: 11px;
  }

  .session-revoke {
    flex: none;
  }

  .password {
    display: flex;
    flex-direction: column;
    gap: 10px;
    margin-top: 16px;
    padding: 16px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface-2);
  }

  .field {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .field-label {
    color: var(--muted);
    font-size: 12px;
    font-weight: 500;
  }

  .field-input {
    height: 34px;
    padding: 0 10px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
    color: var(--text);
    font: inherit;
    font-size: 13px;
  }

  .field-input:focus {
    border-color: var(--accent);
    outline: none;
  }

  .field-error {
    color: var(--danger);
    font-size: 12px;
  }

  .password-hint {
    margin: 0;
    color: var(--muted);
    font-size: 12px;
  }

  .password-actions {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }

  .toast {
    position: fixed;
    bottom: 24px;
    left: 50%;
    z-index: 250;
    padding: 10px 16px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface-2);
    color: var(--text);
    font-size: 13px;
    font-weight: 500;
    transform: translateX(-50%);
  }

  @media (max-width: 899px) {
    .column {
      padding: 20px;
    }

    .identity {
      flex-wrap: wrap;
    }

    .identity-actions {
      width: 100%;
      justify-content: flex-end;
    }
  }

  @media (max-width: 720px) {
    .column {
      gap: 16px;
      padding: 16px 16px 24px;
    }

    .card {
      padding: 16px;
    }

    .identity {
      gap: 12px;
    }

    .who h2 {
      font-size: 18px;
    }

    .identity-actions {
      justify-content: flex-start;
    }

    .btn {
      min-height: 44px;
    }

    .fact {
      flex-wrap: wrap;
      gap: 4px 12px;
      height: auto;
      min-height: 44px;
      padding: 8px 0;
    }

    .fact-value {
      max-width: 100%;
      overflow-wrap: anywhere;
    }

    .share-row {
      flex-wrap: wrap;
      gap: 8px;
    }

    .share-code {
      flex: 1 1 100%;
      font-size: 22px;
      letter-spacing: 0.12em;
      overflow-wrap: anywhere;
    }

    .copy {
      min-height: 44px;
    }

    .sessions-head {
      flex-wrap: wrap;
      gap: 8px;
    }

    .session {
      flex-wrap: wrap;
      gap: 8px 12px;
      padding: 10px 12px;
    }

    .session-revoke {
      min-height: 44px;
    }

    .password {
      padding: 12px;
    }

    .password-actions .btn {
      flex: 1 1 120px;
    }

    .toast {
      right: 16px;
      bottom: calc(72px + env(safe-area-inset-bottom));
      left: 16px;
      max-width: none;
      text-align: center;
      transform: none;
    }
  }
</style>
