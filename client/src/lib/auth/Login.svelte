<script lang="ts">
  import { onMount } from 'svelte';
  import { auth } from '../auth.svelte';
  import { errorText } from '../ipc';

  let email = $state(auth.prefillEmail);
  let password = $state('');
  let emailInput = $state<HTMLInputElement | null>(null);

  const notice = $derived(auth.notice);

  const credentialsError = $derived(auth.error?.code === 'invalid_credentials');
  const generalError = $derived(
    auth.error && !credentialsError ? errorText(auth.error) : '',
  );

  function submit(event: SubmitEvent): void {
    event.preventDefault();
    if (auth.busy) return;
    void auth.login(email, password);
  }

  onMount(() => emailInput?.focus());
</script>

<div class="auth-screen">
  <form class="auth-column" onsubmit={submit} novalidate>
    <div class="auth-brand">
      <h1 class="auth-title">Mane Messenger</h1>
      <p class="auth-sub">Войдите в аккаунт</p>
    </div>

    {#if notice}
      <p class="auth-success" role="status">{notice}</p>
    {/if}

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
        oninput={() => auth.clearError()}
      />
    </label>

    <label class="auth-field">
      <span class="auth-label">Пароль</span>
      <input
        bind:value={password}
        class="auth-input"
        type="password"
        name="password"
        autocomplete="current-password"
        aria-label="Пароль"
        oninput={() => auth.clearError()}
      />
      {#if credentialsError}
        <p class="auth-error">Неверные данные</p>
      {/if}
    </label>

    {#if generalError}
      <p class="auth-error" role="alert">{generalError}</p>
    {/if}

    <button
      type="submit"
      class="auth-button"
      disabled={auth.busy || !email.trim() || !password}
    >
      {#if auth.busy}<span class="auth-spinner" aria-hidden="true"></span>{/if}
      Войти
    </button>

    <button type="button" class="auth-link" onclick={() => auth.setView('reset')}>
      Забыли пароль?
    </button>

    <button type="button" class="auth-link" onclick={() => auth.setView('register')}>
      Создать аккаунт
    </button>
  </form>
</div>
