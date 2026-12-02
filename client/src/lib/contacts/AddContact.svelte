<script lang="ts">
  import { onDestroy, tick } from 'svelte';
  import Avatar from '../Avatar.svelte';
  import Icon from '../Icon.svelte';
  import { contacts } from '../contacts.svelte';
  import { errorText } from '../ipc';
  import { formatLastSeen } from '../time';
  import type { UserDto } from '../api-types';

  let searchField = $state<HTMLInputElement | null>(null);
  let codeField = $state<HTMLInputElement | null>(null);

  function initialsOf(name: string): string {
    return name
      .split(/\s+/)
      .filter(Boolean)
      .slice(0, 2)
      .map((part) => Array.from(part)[0]?.toUpperCase() ?? '')
      .join('');
  }

  function onKeydown(event: KeyboardEvent): void {
    if (event.key === 'Escape' && contacts.open) contacts.close();
  }

  function onSearchInput(event: Event): void {
    contacts.setQuery((event.currentTarget as HTMLInputElement).value);
  }

  function onCodeInput(event: Event): void {
    contacts.setCode((event.currentTarget as HTMLInputElement).value);
  }

  function onCodeKeydown(event: KeyboardEvent): void {
    if (event.key === 'Enter') {
      event.preventDefault();
      void contacts.resolve();
    }
  }

  function pick(user: UserDto): void {
    void contacts.write(user);
  }

  /** Похоже на ник: 3–24 символа `[a-z0-9_]`, можно с ведущим `@`. */
  function looksLikeNick(value: string): boolean {
    return /^@?[a-z0-9_]{3,24}$/i.test(value.trim());
  }

  $effect(() => {
    if (!contacts.open) return;

    void tick().then(() => {
      if (contacts.mode === 'search') searchField?.focus();
      else codeField?.focus();
    });
  });

  onDestroy(() => contacts.close());
</script>

<svelte:window onkeydown={onKeydown} />

{#if contacts.open}
  <div class="overlay">
    <div class="dialog" role="dialog" aria-modal="true" aria-labelledby="contact-title">
      <header class="head">
        <h2 id="contact-title">Добавить контакт</h2>
        <button
          type="button"
          class="close"
          title="Закрыть"
          aria-label="Закрыть добавление контакта"
          onclick={() => contacts.close()}
        >
          <Icon name="close" size={16} />
        </button>
      </header>

      <div class="tabs" role="tablist" aria-label="Способ добавления">
        <button
          type="button"
          role="tab"
          class="tab"
          class:active={contacts.mode === 'search'}
          aria-selected={contacts.mode === 'search'}
          onclick={() => contacts.setMode('search')}
        >
          По @нику
        </button>
        <button
          type="button"
          role="tab"
          class="tab"
          class:active={contacts.mode === 'code'}
          aria-selected={contacts.mode === 'code'}
          onclick={() => contacts.setMode('code')}
        >
          По коду
        </button>
      </div>

      {#if contacts.mode === 'search'}
        <div class="body">
          <label class="field">
            <span class="field-label">Имя или почта</span>
            <span class="input-wrap">
              <Icon name="search" size={15} />
              <input
                bind:this={searchField}
                class="input"
                type="search"
                autocomplete="off"
                placeholder="@ник"
                value={contacts.query}
                oninput={onSearchInput}
              />
            </span>
          </label>

          {#if contacts.searching}
            <p class="hint">Поиск…</p>
          {:else if contacts.searchError}
            <p class="error">{errorText(contacts.searchError)}</p>
          {:else if contacts.query.trim().replace(/^@/, '').length >= 2 && contacts.results.length === 0}
            <p class="hint">
              {#if looksLikeNick(contacts.query)}
                По нику не нашли. Попросите код приглашения — он работает всегда
              {:else}
                Никого не нашли
              {/if}
            </p>
          {/if}

          <div class="results">
            {#each contacts.results as user (user.id)}
              <div class="card">
                <Avatar initials={initialsOf(user.display_name || user.email)} size={36} />
                <span class="who">
                  <span class="name">
                    {user.display_name || user.email}
                    {#if user.deleted_at != null}<span class="deleted">Удалён</span>{/if}
                  </span>
                  {#if user.username}
                    <span class="handle">@{user.username}</span>
                  {:else if user.email}
                    <span class="email">{user.email}</span>
                  {/if}
                  <span class="presence" class:online={user.online === true}>
                    {formatLastSeen(user.last_seen ?? null, user.online === true)}
                  </span>
                </span>
                <button
                  type="button"
                  class="write"
                  disabled={contacts.opening}
                  onclick={() => pick(user)}
                >
                  Написать
                </button>
              </div>
            {/each}
          </div>
        </div>
      {:else}
        <div class="body">
          <label class="field">
            <span class="field-label">Код из 6 символов</span>
            <input
              bind:this={codeField}
              class="input code"
              type="text"
              inputmode="text"
              autocomplete="off"
              autocapitalize="characters"
              spellcheck="false"
              maxlength="6"
              placeholder="ABCDEF"
              value={contacts.code}
              oninput={onCodeInput}
              onkeydown={onCodeKeydown}
            />
          </label>

          <button
            type="button"
            class="resolve"
            disabled={contacts.code.length !== 6 || contacts.resolving}
            onclick={() => void contacts.resolve()}
          >
            {contacts.resolving ? 'Ищем…' : 'Найти'}
          </button>

          {#if contacts.codeError}
            <p class="error">{errorText(contacts.codeError)}</p>
          {/if}

          {#if contacts.found}
            <div class="card">
              <Avatar
                initials={initialsOf(contacts.found.display_name || contacts.found.email)}
                size={36}
              />
              <span class="who">
                <span class="name">{contacts.found.display_name || contacts.found.email}</span>
                {#if contacts.found.username}
                  <span class="handle">@{contacts.found.username}</span>
                {:else if contacts.found.email}
                  <span class="email">{contacts.found.email}</span>
                {/if}
                <span class="presence" class:online={contacts.found.online === true}>
                  {formatLastSeen(contacts.found.last_seen ?? null, contacts.found.online === true)}
                </span>
              </span>
              <button
                type="button"
                class="write"
                disabled={contacts.opening}
                onclick={() => pick(contacts.found!)}
              >
                Написать
              </button>
            </div>
          {/if}
        </div>
      {/if}

      {#if contacts.openError}
        <p class="error footer-error">{errorText(contacts.openError)}</p>
      {/if}
    </div>
  </div>
{/if}

<style>
  .overlay {
    position: fixed;
    inset: 0;
    z-index: 200;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 16px;
    background: color-mix(in srgb, var(--bg) 72%, transparent);
  }

  .dialog {
    display: flex;
    flex-direction: column;
    width: 440px;
    max-width: 100%;
    max-height: calc(100% - 32px);
    border: 1px solid var(--border);
    border-radius: var(--radius-card);
    background: var(--surface);
  }

  .head {
    display: flex;
    flex: none;
    align-items: center;
    justify-content: space-between;
    height: 48px;
    padding: 0 8px 0 16px;
    border-bottom: 1px solid var(--border);
  }

  .head h2 {
    margin: 0;
    font-size: 15px;
    font-weight: 600;
  }

  .close {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 32px;
    height: 32px;
    border-radius: var(--radius);
    color: var(--muted);
    transition: color var(--t) var(--ease);
  }

  .close:hover {
    color: var(--text);
  }

  .tabs {
    display: flex;
    flex: none;
    gap: 4px;
    padding: 8px 16px 0;
  }

  .tab {
    height: 30px;
    padding: 0 10px;
    border-radius: var(--radius);
    color: var(--muted);
    font-size: 13px;
    font-weight: 500;
    transition:
      background-color var(--t) var(--ease),
      color var(--t) var(--ease);
  }

  .tab:hover {
    color: var(--text);
  }

  .tab.active {
    background: var(--surface-2);
    color: var(--text);
  }

  .body {
    display: flex;
    flex-direction: column;
    gap: 10px;
    min-height: 0;
    padding: 12px 16px 16px;
    overflow-y: auto;
  }

  .field {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .field-label {
    color: var(--muted);
    font-size: 12px;
    font-weight: 500;
  }

  .input-wrap {
    display: flex;
    align-items: center;
    gap: 8px;
    height: 36px;
    padding: 0 10px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface-2);
    color: var(--muted);
  }

  .input-wrap:focus-within {
    border-color: var(--accent);
  }

  .input {
    flex: 1;
    min-width: 0;
    height: 34px;
    border: 0;
    background: transparent;
    outline: none;
    color: var(--text);
    font-size: 13px;
  }

  .input.code {
    height: 44px;
    padding: 0 12px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface-2);
    font-family: var(--mono);
    font-size: 22px;
    font-weight: 600;
    letter-spacing: 0.24em;
    text-align: center;
    text-transform: uppercase;
  }

  .input.code:focus {
    border-color: var(--accent);
  }

  .hint {
    margin: 0;
    color: var(--muted);
    font-size: 12px;
  }

  .error {
    margin: 0;
    color: var(--danger);
    font-size: 12px;
  }

  .footer-error {
    padding: 0 16px 14px;
  }

  .results {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .card {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 8px 10px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface-2);
  }

  .who {
    display: flex;
    flex: 1;
    flex-direction: column;
    gap: 1px;
    min-width: 0;
  }

  .name {
    display: flex;
    gap: 6px;
    align-items: baseline;
    overflow: hidden;
    font-size: 13px;
    font-weight: 600;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .deleted {
    color: var(--muted);
    font-size: 11px;
    font-weight: 500;
  }

  .email {
    overflow: hidden;
    color: var(--muted);
    font-size: 12px;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .handle {
    overflow: hidden;
    color: var(--muted);
    font-family: var(--mono);
    font-size: 12px;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .presence {
    overflow: hidden;
    color: var(--muted);
    font-size: 11px;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .presence.online {
    color: var(--success);
  }

  .write {
    flex: none;
    height: 30px;
    padding: 0 12px;
    border: 1px solid color-mix(in srgb, var(--accent) 40%, transparent);
    border-radius: var(--radius);
    color: var(--accent);
    font-size: 12px;
    font-weight: 600;
    transition:
      background-color var(--t) var(--ease),
      opacity var(--t) var(--ease);
  }

  .write:hover:not(:disabled) {
    background: color-mix(in srgb, var(--accent) 12%, transparent);
  }

  .write:disabled {
    opacity: 0.5;
  }

  .resolve {
    height: 36px;
    border: 1px solid color-mix(in srgb, var(--accent) 40%, transparent);
    border-radius: var(--radius);
    background: color-mix(in srgb, var(--accent) 12%, transparent);
    color: var(--accent);
    font-size: 13px;
    font-weight: 600;
  }

  .resolve:disabled {
    border-color: var(--border);
    background: var(--surface-2);
    color: var(--muted);
  }

  @media (max-width: 720px) {
    .overlay {
      padding: 16px;
    }

    .dialog {
      width: 100%;
      max-width: none;
    }

    .close {
      width: 44px;
      height: 44px;
    }

    .tab {
      min-height: 44px;
    }

    .write,
    .resolve {
      min-height: 44px;
    }
  }
</style>
