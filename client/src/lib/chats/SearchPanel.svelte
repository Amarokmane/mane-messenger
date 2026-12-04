<script lang="ts">
  import { onDestroy, onMount, tick } from 'svelte';
  import Icon from '../Icon.svelte';
  import { auth } from '../auth.svelte';
  import { chats } from '../chats.svelte';
  import { toAppError } from '../ipc';
  import { formatDay, formatTime } from '../time';
  import { transport } from '../transport';
  import type { SearchHit } from '../types';

  const DEBOUNCE_MS = 250;
  const MIN_QUERY = 2;
  const PAGE_LIMIT = 20;

  interface SnippetPart {
    text: string;
    mark: boolean;
  }

  let query = $state('');
  let serverHits = $state<SearchHit[]>([]);
  let loading = $state(false);
  let loadingMore = $state(false);
  let searched = $state(false);
  let hasMore = $state(false);
  let error = $state('');
  let activeIndex = $state(0);
  let input = $state<HTMLInputElement | null>(null);
  let listEl = $state<HTMLDivElement | null>(null);

  let seq = 0;
  let debounceTimer: number | null = null;
  let selecting = false;

  const normalized = $derived(query.trim());
  const ready = $derived(normalized.length >= MIN_QUERY);

  /** Локальные совпадения по уже загруженным сообщениям: мгновенно, без сети. */
  const localMatches = $derived.by<SearchHit[]>(() => {
    if (!ready) return [];
    return findLocalMatches(normalized);
  });

  const results = $derived.by<SearchHit[]>(() => {
    const seen = new Set<string>();
    const merged: SearchHit[] = [];

    for (const hit of [...localMatches, ...serverHits]) {
      if (seen.has(hit.id)) continue;
      seen.add(hit.id);
      merged.push(hit);
    }

    return merged;
  });

  function findLocalMatches(needle: string): SearchHit[] {
    const lower = needle.toLocaleLowerCase('ru');
    const myId = auth.user?.id ?? '';
    const myName = auth.user?.display_name ?? 'Вы';
    const hits: SearchHit[] = [];

    for (const conversation of chats.conversations) {
      for (const message of conversation.messages) {
        if (message.deleted) continue;
        if (message.kind && message.kind !== 'text') continue;

        const body = (message.text || message.excerpt || '').trim();
        if (!body || !body.toLocaleLowerCase('ru').includes(lower)) continue;

        hits.push({
          id: message.id,
          conversationId: conversation.id,
          sentAt: message.sentAt,
          senderId: message.sender?.id ?? (message.own ? myId : (conversation.peerId ?? '')),
          senderName: message.sender?.displayName ?? (message.own ? myName : conversation.name),
          snippet: localSnippet(body, needle),
        });
      }
    }

    hits.sort((a, b) => b.sentAt - a.sentAt);
    return hits.slice(0, 50);
  }

  function localSnippet(body: string, needle: string): string {
    const text = body
      .replace(/\s+/g, ' ')
      .replace(/[<>«»]/g, '')
      .trim();
    const index = text.toLocaleLowerCase('ru').indexOf(needle.toLocaleLowerCase('ru'));
    if (index < 0) return text.slice(0, 120);

    const start = Math.max(0, index - 36);
    const end = Math.min(text.length, index + needle.length + 56);
    const prefix = start > 0 ? '…' : '';
    const suffix = end < text.length ? '…' : '';

    return (
      prefix +
      text.slice(start, index) +
      '<' +
      text.slice(index, index + needle.length) +
      '>' +
      text.slice(index + needle.length, end) +
      suffix
    );
  }

  /** Разметка сниппета: сервер присылает `<...>` или «...», иначе ищем запрос. */
  function snippetParts(snippet: string): SnippetPart[] {
    let text = snippet.replace(/\r?\n/g, ' ').trim();
    if (text.startsWith(':')) text = '…' + text.slice(1);
    if (text.endsWith(':')) text = text.slice(0, -1) + '…';

    const parts: SnippetPart[] = [];
    const marker = /<([^<>]*)>|«([^»]*)»/g;
    let last = 0;
    let match: RegExpExecArray | null;

    while ((match = marker.exec(text)) !== null) {
      if (match.index > last) {
        parts.push({ text: text.slice(last, match.index), mark: false });
      }
      const marked = match[1] ?? match[2] ?? '';
      if (marked) parts.push({ text: marked, mark: true });
      last = match.index + match[0].length;
    }

    if (parts.length === 0) {
      return highlightQuery(text, normalized);
    }

    if (last < text.length) {
      parts.push({ text: text.slice(last), mark: false });
    }

    return parts;
  }

  function highlightQuery(text: string, needle: string): SnippetPart[] {
    if (!needle) return [{ text, mark: false }];

    const lowerText = text.toLocaleLowerCase('ru');
    const lower = needle.toLocaleLowerCase('ru');
    const parts: SnippetPart[] = [];
    let index = 0;

    while (index < text.length) {
      const found = lowerText.indexOf(lower, index);
      if (found < 0) {
        parts.push({ text: text.slice(index), mark: false });
        break;
      }
      if (found > index) parts.push({ text: text.slice(index, found), mark: false });
      parts.push({ text: text.slice(found, found + needle.length), mark: true });
      index = found + needle.length;
    }

    return parts;
  }

  function conversationName(id: string): string {
    return chats.conversations.find((conversation) => conversation.id === id)?.name ?? 'Беседа';
  }

  function hitDate(ms: number): string {
    return `${formatDay(ms)} · ${formatTime(ms)}`;
  }

  async function fetchPage(
    needle: string,
    token: number,
    before: string | undefined,
    replace: boolean,
  ): Promise<void> {
    if (replace) {
      loading = true;
      error = '';
    } else {
      loadingMore = true;
    }

    try {
      const page = await transport.searchMessages(needle, {
        before,
        limit: PAGE_LIMIT,
      });

      if (token !== seq) return;

      if (replace) {
        serverHits = page.items;
        searched = true;
      } else {
        const seen = new Set(serverHits.map((hit) => hit.id));
        serverHits = [...serverHits, ...page.items.filter((hit) => !seen.has(hit.id))];
      }

      hasMore = page.hasMore;
      error = '';
    } catch (cause) {
      if (token !== seq) return;
      error = toAppError(cause).message || 'Не удалось выполнить поиск';
      if (replace) searched = true;
    } finally {
      if (token === seq) {
        if (replace) loading = false;
        else loadingMore = false;
      }
    }
  }

  $effect(() => {
    const needle = normalized;
    const token = ++seq;

    if (debounceTimer !== null) {
      window.clearTimeout(debounceTimer);
      debounceTimer = null;
    }

    activeIndex = 0;
    error = '';
    hasMore = false;
    loadingMore = false;
    serverHits = [];

    if (needle.length < MIN_QUERY) {
      loading = false;
      searched = false;
      return;
    }

    loading = true;
    searched = false;

    debounceTimer = window.setTimeout(() => {
      debounceTimer = null;
      void fetchPage(needle, token, undefined, true);
    }, DEBOUNCE_MS);
  });

  function retry(): void {
    if (!ready) return;
    void fetchPage(normalized, ++seq, undefined, true);
  }

  function loadMore(): void {
    if (loadingMore || loading || !hasMore) return;
    const last = serverHits[serverHits.length - 1];
    void fetchPage(normalized, seq, last?.id, false);
  }

  async function scrollActive(): Promise<void> {
    await tick();
    listEl
      ?.querySelector<HTMLElement>(`[data-result-index="${activeIndex}"]`)
      ?.scrollIntoView({ block: 'nearest' });
  }

  function move(delta: number): void {
    if (results.length === 0) return;
    activeIndex = (activeIndex + delta + results.length) % results.length;
    void scrollActive();
  }

  async function choose(hit: SearchHit): Promise<void> {
    if (selecting) return;
    selecting = true;

    try {
      await chats.revealMessage(hit.conversationId, hit.id);
    } finally {
      selecting = false;
    }
  }

  function onInputKeydown(event: KeyboardEvent): void {
    if (event.isComposing) return;

    if (event.key === 'ArrowDown') {
      event.preventDefault();
      move(1);
    } else if (event.key === 'ArrowUp') {
      event.preventDefault();
      move(-1);
    } else if (event.key === 'Enter') {
      event.preventDefault();
      const hit = results[activeIndex];
      if (hit) void choose(hit);
    }
  }

  function onWindowKeydown(event: KeyboardEvent): void {
    if (event.key !== 'Escape') return;
    event.preventDefault();
    chats.closeSearch();
  }

  onMount(() => {
    void tick().then(() => input?.focus());
  });

  onDestroy(() => {
    if (debounceTimer !== null) window.clearTimeout(debounceTimer);
  });
</script>

<svelte:window onkeydown={onWindowKeydown} />

<div
  class="overlay"
  role="presentation"
  onclick={(event) => {
    if (event.target === event.currentTarget) chats.closeSearch();
  }}
>
  <div class="panel" role="dialog" aria-modal="true" aria-labelledby="search-title">
    <h2 id="search-title" class="sr-only">Поиск по сообщениям</h2>

    <div class="search-row">
      <span class="search-icon" aria-hidden="true"><Icon name="search" size={18} /></span>
      <input
        bind:this={input}
        bind:value={query}
        type="search"
        placeholder="Поиск по сообщениям"
        aria-label="Поиск по сообщениям"
        autocomplete="off"
        spellcheck="false"
        onkeydown={onInputKeydown}
      />
      <kbd class="hint">Esc</kbd>
      <button
        type="button"
        class="close"
        title="Закрыть поиск"
        aria-label="Закрыть поиск"
        onclick={() => chats.closeSearch()}
      >
        <Icon name="close" size={16} />
      </button>
    </div>

    {#if !ready}
      <p class="state muted">Введите не меньше двух символов.</p>
    {:else}
      <div class="results scroll-area" bind:this={listEl} role="listbox" aria-label="Результаты поиска">
        {#if error}
          <div class="state error" role="alert">
            <p>{error}</p>
            <button type="button" class="retry" onclick={retry}>Повторить</button>
          </div>
        {:else if results.length === 0 && loading}
          <p class="state muted">Поиск…</p>
        {:else if results.length === 0 && searched}
          <p class="state muted">Ничего не найдено.</p>
        {/if}

        {#each results as hit, index (hit.id)}
          <button
            type="button"
            class="hit"
            class:active={index === activeIndex}
            role="option"
            aria-selected={index === activeIndex}
            data-result-index={index}
            onclick={() => void choose(hit)}
            onmouseenter={() => {
              activeIndex = index;
            }}
          >
            <span class="hit-head">
              <span class="conversation">{conversationName(hit.conversationId)}</span>
              <span class="meta num">{hitDate(hit.sentAt)}</span>
            </span>
            <span class="sender">{hit.senderName || conversationName(hit.conversationId)}</span>
            <span class="snippet">
              {#each snippetParts(hit.snippet) as part}
                {#if part.mark}<mark>{part.text}</mark>{:else}{part.text}{/if}
              {/each}
            </span>
          </button>
        {/each}

        {#if loading && results.length > 0}
          <p class="state muted">Ищем в истории…</p>
        {/if}

        {#if loadingMore}
          <p class="state muted">Загрузка…</p>
        {:else if hasMore}
          <button type="button" class="more" onclick={loadMore}>Показать ещё</button>
        {/if}
      </div>
    {/if}
  </div>
</div>

<style>
  .overlay {
    position: fixed;
    inset: 0;
    z-index: 220;
    display: flex;
    justify-content: center;
    padding: max(12vh, 48px) 16px 16px;
    background: color-mix(in srgb, var(--bg) 60%, transparent);
    -webkit-backdrop-filter: blur(4px);
    backdrop-filter: blur(4px);
  }

  .panel {
    display: flex;
    flex-direction: column;
    width: min(640px, 100%);
    max-height: min(620px, calc(100dvh - 96px));
    border: 1px solid var(--border);
    border-radius: var(--radius-panel);
    background: var(--surface);
    box-shadow: var(--shadow-float);
    overflow: hidden;
  }

  @media (max-width: 720px) {
    .overlay {
      padding: 12px;
    }

    .panel {
      max-height: calc(100dvh - 24px);
    }
  }

  .sr-only {
    position: absolute;
    width: 1px;
    height: 1px;
    margin: -1px;
    padding: 0;
    overflow: hidden;
    clip: rect(0 0 0 0);
    white-space: nowrap;
    border: 0;
  }

  .search-row {
    display: flex;
    flex: none;
    align-items: center;
    gap: 10px;
    min-height: 56px;
    padding: 0 12px 0 16px;
    border-bottom: 1px solid var(--border);
  }

  .search-icon {
    display: inline-flex;
    color: var(--muted);
  }

  input {
    flex: 1;
    min-width: 0;
    height: 40px;
    border: 0;
    background: none;
    color: var(--text);
    font-size: 15px;
    outline: none;
  }

  input::placeholder {
    color: var(--muted);
  }

  input::-webkit-search-cancel-button {
    display: none;
  }

  .hint {
    flex: none;
    padding: 2px 6px;
    border: 1px solid var(--border);
    border-radius: 6px;
    color: var(--muted);
    font-family: var(--mono);
    font-size: 10px;
    line-height: 1.4;
  }

  .close {
    display: inline-flex;
    flex: none;
    align-items: center;
    justify-content: center;
    width: 28px;
    height: 28px;
    border-radius: var(--radius);
    color: var(--muted);
  }

  .close:hover {
    background: var(--surface-2);
    color: var(--text);
  }

  .results {
    display: flex;
    flex: 1;
    flex-direction: column;
    gap: 2px;
    min-height: 0;
    padding: 8px;
    overflow-y: auto;
  }

  .state {
    margin: 0;
    padding: 20px 12px;
    font-size: 13px;
    text-align: center;
  }

  .state.muted {
    color: var(--muted);
  }

  .state.error {
    color: var(--danger);
  }

  .retry,
  .more {
    align-self: center;
    margin: 4px auto 8px;
    padding: 7px 14px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface-2);
    color: var(--text);
    font-size: 13px;
  }

  .retry:hover,
  .more:hover {
    border-color: var(--accent);
    color: var(--accent);
  }

  .hit {
    display: flex;
    flex-direction: column;
    gap: 3px;
    width: 100%;
    padding: 10px 12px;
    border: 1px solid transparent;
    border-radius: var(--radius);
    color: var(--text);
    text-align: left;
  }

  .hit:hover,
  .hit.active {
    border-color: var(--border);
    background: var(--surface-2);
  }

  .hit-head {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: 12px;
  }

  .conversation {
    overflow: hidden;
    font-size: 13px;
    font-weight: 600;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .meta {
    flex: none;
    color: var(--muted);
    font-size: 11px;
  }

  .sender {
    color: var(--muted);
    font-size: 12px;
  }

  .snippet {
    display: block;
    font-size: 13px;
    line-height: 1.45;
    overflow-wrap: anywhere;
  }

  .snippet :global(mark) {
    border-radius: 3px;
    background: color-mix(in srgb, var(--accent) 22%, transparent);
    color: var(--text);
    font-weight: 600;
  }
</style>
