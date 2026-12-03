<script lang="ts">
  import Icon from '../Icon.svelte';
  import {
    ALL_EMOJI,
    EMOJI_CATEGORIES,
    filterEmoji,
    loadRecent,
    rememberEmoji,
    type EmojiEntry,
  } from './emoji';

  let { onPick }: { onPick: (char: string) => void } = $props();

  const NAME_BY_CHAR = new Map(ALL_EMOJI.map((entry) => [entry.char, entry.name]));

  let query = $state('');
  let active = $state(EMOJI_CATEGORIES[0]?.id ?? '');
  let recent = $state<string[]>(loadRecent());

  const searching = $derived(query.trim().length > 0);
  const results = $derived(searching ? filterEmoji(query) : []);
  const category = $derived(EMOJI_CATEGORIES.find((item) => item.id === active));
  const recentEntries = $derived(
    recent.map((char) => ({ char, name: NAME_BY_CHAR.get(char) ?? char })),
  );

  function pick(entry: EmojiEntry): void {
    recent = rememberEmoji(entry.char);
    onPick(entry.char);
  }

  function chooseCategory(id: string): void {
    active = id;
    query = '';
  }
</script>

<div class="emoji-picker">
  <label class="emoji-search">
    <span class="search-icon" aria-hidden="true">
      <Icon name="search" size={14} />
    </span>
    <input
      type="search"
      bind:value={query}
      placeholder="Поиск эмодзи"
      aria-label="Поиск эмодзи"
      autocomplete="off"
      spellcheck="false"
    />
  </label>

  {#if !searching}
    <div class="emoji-tabs" role="tablist" aria-label="Категории эмодзи">
      {#each EMOJI_CATEGORIES as item (item.id)}
        <button
          type="button"
          role="tab"
          class="tab"
          class:active={item.id === active}
          aria-selected={item.id === active}
          title={item.label}
          aria-label={item.label}
          onclick={() => chooseCategory(item.id)}
        >
          <span aria-hidden="true">{item.items[0]?.char}</span>
        </button>
      {/each}
    </div>
  {/if}

  <div class="emoji-scroll scroll-area">
    {#if searching}
      {#if results.length > 0}
        <div class="emoji-grid" role="group" aria-label="Результаты поиска">
          {#each results as entry (entry.char)}
            <button
              type="button"
              class="emoji"
              title={entry.name}
              aria-label={entry.name}
              onclick={() => pick(entry)}
            >
              {entry.char}
            </button>
          {/each}
        </div>
      {:else}
        <p class="empty">Ничего не найдено</p>
      {/if}
    {:else}
      {#if recentEntries.length > 0}
        <p class="group-label">Недавние</p>
        <div class="emoji-grid" role="group" aria-label="Недавние эмодзи">
          {#each recentEntries as entry (entry.char)}
            <button
              type="button"
              class="emoji"
              title={entry.name}
              aria-label={entry.name}
              onclick={() => pick(entry)}
            >
              {entry.char}
            </button>
          {/each}
        </div>
      {/if}

      {#if category}
        <p class="group-label">{category.label}</p>
        <div class="emoji-grid" role="group" aria-label={category.label}>
          {#each category.items as entry (entry.char)}
            <button
              type="button"
              class="emoji"
              title={entry.name}
              aria-label={entry.name}
              onclick={() => pick(entry)}
            >
              {entry.char}
            </button>
          {/each}
        </div>
      {/if}
    {/if}
  </div>
</div>

<style>
  .emoji-picker {
    display: flex;
    flex-direction: column;
    height: 100%;
    min-height: 0;
  }

  .emoji-search {
    display: flex;
    flex: none;
    align-items: center;
    gap: 6px;
    margin: 8px 8px 6px;
    padding: 0 8px;
    border: 1px solid color-mix(in srgb, var(--border) 82%, var(--surface));
    border-radius: 9px;
    background: var(--surface2);
    color: var(--muted);
  }

  .search-icon {
    display: inline-flex;
    flex: none;
  }

  .emoji-search input {
    flex: 1;
    min-width: 0;
    height: 30px;
    padding: 0;
    border: 0;
    background: transparent;
    color: var(--text);
    font-size: 13px;
    outline: none;
  }

  .emoji-search input::placeholder {
    color: var(--muted);
  }

  .emoji-search:focus-within {
    border-color: color-mix(in srgb, var(--accent) 55%, var(--border));
  }

  .emoji-tabs {
    display: flex;
    flex: none;
    gap: 2px;
    padding: 0 8px 6px;
    overflow-x: auto;
    scrollbar-width: none;
  }

  .emoji-tabs::-webkit-scrollbar {
    display: none;
  }

  .tab {
    display: inline-flex;
    flex: 1;
    align-items: center;
    justify-content: center;
    min-width: 32px;
    height: 30px;
    border: 0;
    border-radius: 8px;
    background: transparent;
    font-size: 17px;
    line-height: 1;
    transition: background-color var(--t) var(--ease);
  }

  .tab:hover {
    background: color-mix(in srgb, var(--text) 6%, transparent);
  }

  .tab.active {
    background: color-mix(in srgb, var(--accent) 16%, transparent);
  }

  .tab:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
  }

  .emoji-scroll {
    flex: 1;
    min-height: 0;
    padding: 0 8px 8px;
    overflow-y: auto;
    overscroll-behavior: contain;
  }

  .group-label {
    margin: 6px 2px 4px;
    color: var(--muted);
    font-size: 11px;
    font-weight: 600;
    letter-spacing: 0.02em;
    text-transform: uppercase;
  }

  .emoji-grid {
    display: grid;
    grid-template-columns: repeat(8, minmax(0, 1fr));
    gap: 2px;
  }

  .emoji {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    aspect-ratio: 1;
    min-height: 34px;
    padding: 0;
    border: 0;
    border-radius: 7px;
    background: transparent;
    font-size: 22px;
    line-height: 1;
    transition: background-color var(--t) var(--ease);
  }

  .emoji:hover {
    background: color-mix(in srgb, var(--text) 8%, transparent);
  }

  .emoji:active {
    background: color-mix(in srgb, var(--accent) 18%, transparent);
  }

  .emoji:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
  }

  .empty {
    margin: 18px 0;
    color: var(--muted);
    font-size: 13px;
    text-align: center;
  }

  @media (max-width: 480px) {
    .emoji-grid {
      gap: 1px;
    }

    .emoji {
      min-height: 32px;
      font-size: 20px;
    }

    .tab {
      height: 28px;
      font-size: 16px;
    }
  }
</style>
