<script lang="ts">
  import { onMount } from 'svelte';

  let {
    title,
    description = '',
    confirmLabel = 'Подтвердить',
    danger = false,
    requireEmail = false,
    emailPlaceholder = 'Email пользователя',
    busy = false,
    error = '',
    onconfirm,
    oncancel,
  }: {
    title: string;
    description?: string;
    confirmLabel?: string;
    danger?: boolean;
    requireEmail?: boolean;
    emailPlaceholder?: string;
    busy?: boolean;
    error?: string;
    onconfirm: (password: string, email: string) => void;
    oncancel: () => void;
  } = $props();

  let password = $state('');
  let email = $state('');
  let localError = $state('');
  let passwordInput = $state<HTMLInputElement | null>(null);

  const shownError = $derived(localError || error);

  function submit(event: SubmitEvent): void {
    event.preventDefault();
    if (busy) return;

    localError = '';

    if (requireEmail && !email.trim()) {
      localError = 'Укажите email пользователя';
      return;
    }

    if (!password) {
      localError = 'Введите пароль администратора';
      return;
    }

    onconfirm(password, email.trim());
  }

  function onKeydown(event: KeyboardEvent): void {
    if (event.key === 'Escape' && !busy) {
      event.preventDefault();
      oncancel();
    }
  }

  onMount(() => passwordInput?.focus());
</script>

<svelte:window onkeydown={onKeydown} />

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
<div
  class="admin-modal-backdrop"
  role="presentation"
  onclick={(event) => {
    if (event.target === event.currentTarget && !busy) oncancel();
  }}
>
  <div class="admin-modal" role="dialog" aria-modal="true" aria-label={title}>
    <form class="admin-modal-form" onsubmit={submit}>
    <h2 class="admin-modal-title">{title}</h2>

    {#if description}
      <p class="admin-modal-text">{description}</p>
    {/if}

    {#if requireEmail}
      <label class="admin-field">
        <span class="admin-field-label">Email пользователя</span>
        <input
          class="admin-input"
          type="email"
          bind:value={email}
          placeholder={emailPlaceholder}
          autocomplete="off"
          spellcheck="false"
          disabled={busy}
          aria-label="Email пользователя"
        />
      </label>
    {/if}

    <label class="admin-field">
      <span class="admin-field-label">Пароль администратора</span>
      <input
        bind:this={passwordInput}
        class="admin-input"
        type="password"
        bind:value={password}
        autocomplete="current-password"
        disabled={busy}
        aria-label="Пароль администратора"
      />
    </label>

    {#if shownError}
      <p class="admin-modal-error" role="alert">{shownError}</p>
    {/if}

    <div class="admin-modal-actions">
      <button type="button" class="admin-btn-ghost" onclick={oncancel} disabled={busy}>
        Отмена
      </button>
      <button
        type="submit"
        class={danger ? 'admin-btn-danger' : 'admin-btn'}
        disabled={busy}
      >
        {busy ? 'Выполняется…' : confirmLabel}
      </button>
    </div>
    </form>
  </div>
</div>
