<script lang="ts">
  import { onMount } from 'svelte';
  import { auth } from '../auth.svelte';
  import { errorText } from '../ipc';

  let email = $state(auth.prefillEmail);
  let token = $state('');
  let password = $state('');
  let confirm = $state('');

  let localErrors = $state<{
    email?: string;
    token?: string;
    password?: string;
    confirm?: string;
  }>({});

  let emailInput = $state<HTMLInputElement | null>(null);

  const serverCode = $derived(auth.error?.code ?? '');
  const tokenServerError = $derived(
    serverCode === 'invalid_token' ? 'Код неверный или истёк, попросите новый' : '',
  );
  const passwordServerError = $derived(
    serverCode === 'validation_failed' ? errorText(auth.error) : '',
  );
  const fieldServerCodes = ['invalid_token', 'validation_failed'];
  const generalError = $derived(
    auth.error && !fieldServerCodes.includes(serverCode) ? errorText(auth.error) : '',
  );

  const emailError = $derived(localErrors.email);
  const tokenError = $derived(localErrors.token || tokenServerError);
  const passwordError = $derived(localErrors.password || passwordServerError);
  const confirmError = $derived(localErrors.confirm);

  function validate(): boolean {
    const errors: typeof localErrors = {};
    const mail = email.trim();

    if (!mail) errors.email = 'Укажите email';
    else if (!/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(mail)) errors.email = 'Некорректный email';

    if (!/^\d{8}$/.test(token.trim())) errors.token = 'Код — 8 цифр из админки';

    if (password.length < 10) errors.password = 'Минимум 10 символов';
    else if (password.length > 128) errors.password = 'Максимум 128 символов';

    if (password !== confirm) errors.confirm = 'Пароли не совпадают';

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

    void auth.resetPassword(email, token, password);
  }

  onMount(() => emailInput?.focus());
</script>

<div class="auth-screen">
  <form class="auth-column" onsubmit={submit} novalidate>
    <div class="auth-brand">
      <h1 class="auth-title">Mane Messenger</h1>
      <p class="auth-sub">Восстановление пароля</p>
    </div>

    <label class="auth-field">
      <span class="auth-label">Email</span>
      <input
        bind:this={emailInput}
        bind:value={email}
        class="auth-input"
        type="email"
        name="email"
        autocomplete="username"
        spellcheck="false"
        placeholder="you@example.com"
        aria-label="Email"
        oninput={() => clearLocal('email')}
      />
      {#if emailError}
        <p class="auth-error">{emailError}</p>
      {/if}
    </label>

    <label class="auth-field">
      <span class="auth-label">Код из админки</span>
      <input
        bind:value={token}
        class="auth-input"
        type="text"
        name="token"
        inputmode="numeric"
        pattern="[0-9]*"
        maxlength="8"
        placeholder="12345678"
        autocomplete="one-time-code"
        spellcheck="false"
        aria-label="Код из админки"
        oninput={() => clearLocal('token')}
      />
      <p class="auth-hint">Код из 8 цифр выдаёт администратор. Действует 15 минут и используется один раз</p>
      {#if tokenError}
        <p class="auth-error">{tokenError}</p>
      {/if}
    </label>

    <label class="auth-field">
      <span class="auth-label">Новый пароль</span>
      <input
        bind:value={password}
        class="auth-input"
        type="password"
        name="new-password"
        autocomplete="new-password"
        aria-label="Новый пароль"
        oninput={() => clearLocal('password')}
      />
      {#if passwordError}
        <p class="auth-error">{passwordError}</p>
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
        aria-label="Повторите пароль"
        oninput={() => clearLocal('confirm')}
      />
      {#if confirmError}
        <p class="auth-error">{confirmError}</p>
      {/if}
    </label>

    {#if generalError}
      <p class="auth-error" role="alert">{generalError}</p>
    {/if}

    <button type="submit" class="auth-button" disabled={auth.busy}>
      {#if auth.busy}<span class="auth-spinner" aria-hidden="true"></span>{/if}
      Изменить пароль
    </button>

    <button type="button" class="auth-link" onclick={() => auth.setView('login')}>
      Назад ко входу
    </button>
  </form>
</div>
