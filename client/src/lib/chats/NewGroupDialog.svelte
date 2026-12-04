<script lang="ts">
  import { tick } from 'svelte';
  import { chats } from '../chats.svelte';
  import { toAppError } from '../ipc';
  import Avatar from '../Avatar.svelte';
  import type { Conversation } from '../types';

  let { onclose }: { onclose: () => void } = $props();

  let dialog = $state<HTMLDivElement | null>(null);
  let titleInput = $state<HTMLInputElement | null>(null);
  let title = $state('');
  let search = $state('');
  let selected = $state<string[]>([]);
  let busy = $state(false);
  let error = $state('');

  /** Известные собеседники — участники существующих direct-бесед. */
  const candidates = $derived.by(() => {
    const seen = new Set<string>();
    const items: Conversation[] = [];

    for (const conversation of chats.conversations) {
      if (conversation.kind !== 'direct' || !conversation.peerId) continue;
      if (seen.has(conversation.peerId)) continue;
      seen.add(conversation.peerId);
      items.push(conversation);
    }

    return items.sort((a, b) => a.name.localeCompare(b.name, 'ru'));
  });

  const filtered = $derived.by(() => {
    const query = search.trim().toLowerCase();
    if (!query) return candidates;
    return candidates.filter(
      (conversation) =>
        conversation.name.toLowerCase().includes(query) ||
        (conversation.username ?? '').toLowerCase().includes(query),
    );
  });

  const validTitle = $derived(title.trim().length >= 1 && title.trim().length <= 64);
  const canCreate = $derived(validTitle && selected.length >= 1 && !busy);

  function toggle(id: string): void {
    selected = selected.includes(id)
      ? selected.filter((item) => item !== id)
      : [...selected, id];
  }

  async function create(): Promise<void> {
    if (!canCreate) return;

    busy = true;
    error = '';

    try {
      await chats.createGroup(title.trim(), selected);
      onclose();
    } catch (err) {
      error = toAppError(err).message;
    } finally {
      busy = false;
    }
  }

  function onKeydown(event: KeyboardEvent): void {
    if (event.key === 'Escape' && !busy) {
      event.preventDefault();
      event.stopPropagation();
      onclose();
    }

    if (event.key !== 'Tab') return;

    const node = dialog;
    if (!node) return;

    const items = Array.from(
      node.querySelectorAll<HTMLElement>(
        'button:not([disabled]), input:not([disabled]), [tabindex]:not([tabindex="-1"])',
      ),
    ).filter((element) => element.getClientRects().length > 0);
    if (items.length === 0) return;

    const first = items[0];
    const last = items[items.length - 1];
    const active = document.activeElement;

    if (event.shiftKey && (active === first || !node.contains(active))) {
      event.preventDefault();
      last.focus();
    } else if (!event.shiftKey && (active === last || !node.contains(active))) {
      event.preventDefault();
      first.focus();
    }
  }

  $effect(() => {
    void tick().then(() => titleInput?.focus());
  });
</script>

<svelte:window onkeydown={onKeydown} />

<div
  class="overlay"
  role="presentation"
  onclick={(event) => {
    if (event.target === event.currentTarget && !busy) onclose();
  }}
>
  <div
    bind:this={dialog}
    class="dialog"
    role="dialog"
    aria-modal="true"
    aria-labelledby="new-group-title"
  >
    <h2 id="new-group-title">Новая группа</h2>

    <label class="field">
      <span>Название</span>
      <input
        bind:this={titleInput}
        bind:value={title}
        maxlength="64"
        placeholder="Например, Команда"
        aria-label="Название группы"
      />
    </label>

    <label class="field">
      <span>Участники <span class="count num">{selected.length}</span></span>
      <input
        bind:value={search}
        placeholder="Поиск по известным контактам"
        aria-label="Поиск участников"
      />
    </label>

    {#if candidates.length === 0}
      <p class="dialog-text">
        Пока нет известных контактов. Начните диалог или добавьте контакт — он появится здесь.
      </p>
    {:else if filtered.length === 0}
      <p class="dialog-text">Никого не нашлось.</p>
    {:else}
      <ul class="list scroll-area">
        {#each filtered as conversation (conversation.id)}
          {@const id = conversation.peerId ?? ''}
          <li>
            <button
              type="button"
              class="peer"
              class:on={selected.includes(id)}
              aria-pressed={selected.includes(id)}
              disabled={busy}
              onclick={() => toggle(id)}
            >
              <span class="check" aria-hidden="true">
                {#if selected.includes(id)}
                  <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="3" stroke-linecap="round" stroke-linejoin="round">
                    <path d="M20 6 9 17l-5-5" />
                  </svg>
                {/if}
              </span>
              <Avatar initials={conversation.initials} size={30} src={conversation.avatarUrl} />
              <span class="who">
                <span class="name">{conversation.name}</span>
                {#if conversation.username}
                  <span class="handle">@{conversation.username}</span>
                {/if}
              </span>
            </button>
          </li>
        {/each}
      </ul>
    {/if}

    {#if error}
      <p class="dialog-error" role="alert">{error}</p>
    {/if}

    <div class="dialog-actions">
      <button type="button" class="dialog-btn" disabled={busy} onclick={onclose}>
        Отмена
      </button>
      <button
        type="button"
        class="dialog-btn primary"
        disabled={!canCreate}
        onclick={() => void create()}
      >
        {busy ? 'Создание…' : 'Создать'}
      </button>
    </div>
  </div>
</div>

<style>
  .overlay {
    position: fixed;
    inset: 0;
    z-index: 200;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 16px;
    background: color-mix(in srgb, var(--bg) 66%, transparent);
    -webkit-backdrop-filter: blur(6px);
    backdrop-filter: blur(6px);
  }

  .dialog {
    display: flex;
    flex-direction: column;
    width: 400px;
    max-width: 100%;
    max-height: min(560px, calc(100vh - 48px));
    padding: 20px;
    border: 1px solid var(--border);
    border-radius: var(--radius-panel);
    background: var(--surface);
    box-shadow: var(--shadow-float);
  }

  h2 {
    margin: 0 0 14px;
    font-size: 16px;
    font-weight: 600;
    letter-spacing: -0.01em;
  }

  .field {
    display: flex;
    flex-direction: column;
    gap: 6px;
    margin-bottom: 12px;
    color: var(--muted);
    font-size: 12px;
    font-weight: 500;
  }

  .count {
    margin-left: 4px;
    color: var(--muted);
  }

  input {
    height: 36px;
    padding: 0 10px;
    border: 1px solid var(--border);
    border-radius: 10px;
    background: var(--surface-2);
    color: var(--text);
    font-size: 14px;
    font-weight: 400;
  }

  input:focus-visible {
    border-color: var(--accent);
    outline: none;
  }

  .dialog-text {
    margin: 4px 0 0;
    color: var(--muted);
    font-size: 13px;
    line-height: 1.5;
  }

  .list {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-height: 0;
    margin: 2px 0 0;
    padding: 0;
    overflow-y: auto;
    list-style: none;
  }

  .peer {
    display: flex;
    align-items: center;
    gap: 10px;
    width: 100%;
    height: 48px;
    padding: 0 8px;
    border-radius: 10px;
    color: var(--text);
    text-align: left;
    transition: background-color var(--t) var(--ease);
  }

  @media (hover: hover) {
    .peer:hover:not(:disabled) {
      background: color-mix(in srgb, var(--text) 6%, var(--surface));
    }
  }

  .peer.on {
    background: color-mix(in srgb, var(--accent) 12%, var(--surface));
  }

  .check {
    display: inline-flex;
    flex: none;
    align-items: center;
    justify-content: center;
    width: 18px;
    height: 18px;
    border: 1px solid var(--border);
    border-radius: 5px;
    color: var(--accent-text);
  }

  .peer.on .check {
    border-color: var(--accent);
    background: var(--accent);
  }

  .who {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }

  .name {
    overflow: hidden;
    font-size: 14px;
    font-weight: 500;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .handle {
    overflow: hidden;
    color: var(--muted);
    font-size: 12px;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .dialog-error {
    margin: 10px 0 0;
    color: var(--danger);
    font-size: 12px;
  }

  .dialog-actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    margin-top: 16px;
  }

  .dialog-btn {
    height: 32px;
    padding: 0 14px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface-2);
    color: var(--text);
    font-size: 13px;
    font-weight: 500;
    transition: border-color var(--t) var(--ease);
  }

  .dialog-btn:hover:not(:disabled) {
    border-color: var(--muted);
  }

  .dialog-btn.primary {
    border-color: transparent;
    background: var(--accent);
    color: var(--accent-text);
  }

  .dialog-btn.primary:hover:not(:disabled) {
    background: color-mix(in srgb, var(--accent) 88%, var(--text));
  }

  .dialog-btn:disabled {
    opacity: 0.55;
    cursor: default;
  }
</style>
