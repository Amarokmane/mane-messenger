<script lang="ts">
  import { onMount } from 'svelte';
  import Icon from '../Icon.svelte';
  import { transport } from '../transport';
  import { toAppError } from '../ipc';
  import type { Sticker, StickerPack } from '../types';
  import { originalUrl, uploadFile } from './attachments';
  import StickerEditor from './StickerEditor.svelte';

  let {
    onsend,
  }: {
    /** Отправка в активную беседу; композер закрывает поповер. */
    onsend: (sticker: Sticker) => void | Promise<void>;
  } = $props();

  const LIMIT = 512 * 1024;

  let packs = $state<StickerPack[]>([]);
  let urls = $state<Record<string, string>>({});
  let status = $state<'loading' | 'ready' | 'error'>('loading');
  let error = $state('');
  let activeId = $state('');
  let manage = $state(false);
  let busy = $state(false);
  let sendingId = $state<string | null>(null);

  let creating = $state(false);
  let newTitle = $state('');
  let renameId = $state<string | null>(null);
  let renameTitle = $state('');

  let fileInput = $state<HTMLInputElement | null>(null);
  let uploadPackId = $state<string | null>(null);
  let editorFile = $state<File | null>(null);

  const visible = $derived(packs.filter((pack) => !pack.hidden));
  const active = $derived(
    visible.find((pack) => pack.id === activeId) ?? visible[0] ?? null,
  );

  function messageOf(cause: unknown): string {
    const code = (cause as { code?: string } | null)?.code;
    if (code === 'local.network') return 'Нет связи с сервером';
    return toAppError(cause).message || 'Не удалось выполнить действие';
  }

  async function resolveUrls(list: Sticker[]): Promise<void> {
    const pending = list.filter((sticker) => !urls[sticker.id]);
    if (pending.length === 0) return;

    const resolved = await Promise.all(
      pending.map(async (sticker) => ({
        id: sticker.id,
        url: await originalUrl(sticker.blobSha),
      })),
    );
    const next = { ...urls };
    for (const item of resolved) {
      if (item.url) next[item.id] = item.url;
    }
    urls = next;
  }

  async function load(): Promise<void> {
    status = 'loading';
    error = '';
    try {
      const loaded = await transport.stickerPacks();
      packs = loaded;
      if (!visible.some((pack) => pack.id === activeId)) {
        activeId = visible[0]?.id ?? '';
      }
      status = 'ready';
      void resolveUrls(loaded.flatMap((pack) => pack.stickers));
    } catch (cause) {
      status = 'error';
      error = messageOf(cause);
    }
  }

  onMount(() => {
    void load();
  });

  async function send(sticker: Sticker): Promise<void> {
    if (busy) return;
    busy = true;
    sendingId = sticker.id;
    error = '';
    try {
      await onsend(sticker);
    } catch (cause) {
      error = messageOf(cause);
    } finally {
      busy = false;
      sendingId = null;
    }
  }

  async function createPack(): Promise<void> {
    const title = newTitle.trim();
    if (!title || busy) return;
    busy = true;
    error = '';
    try {
      const pack = await transport.createStickerPack(title);
      packs = [...packs, pack];
      activeId = pack.id;
      newTitle = '';
      creating = false;
    } catch (cause) {
      error = messageOf(cause);
    } finally {
      busy = false;
    }
  }

  function startRename(pack: StickerPack): void {
    renameId = pack.id;
    renameTitle = pack.title;
  }

  async function saveRename(): Promise<void> {
    const id = renameId;
    const title = renameTitle.trim();
    if (!id || !title || busy) return;
    busy = true;
    error = '';
    try {
      const updated = await transport.updateStickerPack(id, { title });
      packs = packs.map((pack) => (pack.id === id ? updated : pack));
      renameId = null;
    } catch (cause) {
      error = messageOf(cause);
    } finally {
      busy = false;
    }
  }

  async function toggleHidden(pack: StickerPack): Promise<void> {
    if (busy) return;
    busy = true;
    error = '';
    try {
      const updated = await transport.updateStickerPack(pack.id, {
        hidden: !pack.hidden,
      });
      packs = packs.map((item) => (item.id === pack.id ? updated : item));
      if (updated.hidden && activeId === updated.id) {
        activeId = packs.find((item) => !item.hidden && item.id !== updated.id)?.id ?? '';
      }
    } catch (cause) {
      error = messageOf(cause);
    } finally {
      busy = false;
    }
  }

  async function removePack(pack: StickerPack): Promise<void> {
    if (busy) return;
    if (!confirm(`Удалить набор «${pack.title}» вместе со стикерами?`)) return;
    busy = true;
    error = '';
    try {
      await transport.deleteStickerPack(pack.id);
      packs = packs.filter((item) => item.id !== pack.id);
      if (activeId === pack.id) activeId = '';
    } catch (cause) {
      error = messageOf(cause);
    } finally {
      busy = false;
    }
  }

  async function removeSticker(pack: StickerPack, sticker: Sticker): Promise<void> {
    if (busy) return;
    if (!confirm('Удалить стикер из набора?')) return;
    busy = true;
    error = '';
    try {
      await transport.deleteSticker(sticker.id);
      packs = packs.map((item) =>
        item.id === pack.id
          ? { ...item, stickers: item.stickers.filter((entry) => entry.id !== sticker.id) }
          : item,
      );
    } catch (cause) {
      error = messageOf(cause);
    } finally {
      busy = false;
    }
  }

  function chooseFile(packId: string): void {
    uploadPackId = packId;
    if (fileInput) {
      fileInput.value = '';
      fileInput.click();
    }
  }

  function onFile(event: Event): void {
    const input = event.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    input.value = '';
    if (!file) return;

    if (file.type !== 'image/png' && file.type !== 'image/webp') {
      error = 'Нужен PNG или WebP';
      return;
    }
    if (file.size > 10 * 1024 * 1024) {
      error = 'Файл больше 10 МБ';
      return;
    }

    error = '';
    editorFile = file;
  }

  async function saveEditor(file: File): Promise<void> {
    const packId = uploadPackId;
    if (!packId) return;
    if (file.size > LIMIT) {
      error = 'Стикер больше 512 КБ';
      return;
    }

    busy = true;
    error = '';
    try {
      const attachment = await uploadFile(file);
      await transport.addSticker(packId, attachment.sha);
      editorFile = null;
      uploadPackId = null;
      await load();
    } catch (cause) {
      error = messageOf(cause);
    } finally {
      busy = false;
    }
  }
</script>

<div class="packs">
  <div class="head">
    {#if manage}
      <span class="title">Управление наборами</span>
      <button type="button" class="ghost" onclick={() => (manage = false)}>
        Готово
      </button>
    {:else}
      <div class="chips" role="tablist" aria-label="Наборы стикеров">
        {#each visible as pack (pack.id)}
          <button
            type="button"
            role="tab"
            class="chip"
            class:active={active?.id === pack.id}
            aria-selected={active?.id === pack.id}
            onclick={() => (activeId = pack.id)}
          >
            {pack.title}
          </button>
        {/each}
        {#if visible.length === 0}
          <span class="title">Мои стикеры</span>
        {/if}
      </div>
      <button
        type="button"
        class="icon"
        title="Создать набор"
        aria-label="Создать набор"
        onclick={() => {
          creating = true;
          manage = false;
        }}
      >
        <Icon name="plus" size={16} />
      </button>
      <button
        type="button"
        class="icon"
        title="Управление наборами"
        aria-label="Управление наборами"
        onclick={() => {
          manage = true;
          creating = false;
        }}
      >
        <Icon name="settings" size={16} />
      </button>
    {/if}
  </div>

  {#if creating}
    <form
      class="create"
      onsubmit={(event) => {
        event.preventDefault();
        void createPack();
      }}
    >
      <input
        type="text"
        placeholder="Название набора"
        maxlength="64"
        bind:value={newTitle}
      />
      <button type="submit" class="small" disabled={busy || !newTitle.trim()}>
        Создать
      </button>
      <button type="button" class="small ghost" onclick={() => (creating = false)}>
        Отмена
      </button>
    </form>
  {/if}

  {#if error}
    <p class="error">{error}</p>
  {/if}

  {#if manage}
    <div class="manager">
      {#each packs as pack (pack.id)}
        <section class="pack-row" class:hidden={pack.hidden}>
          <div class="pack-head">
            {#if renameId === pack.id}
              <form
                class="rename"
                onsubmit={(event) => {
                  event.preventDefault();
                  void saveRename();
                }}
              >
                <input type="text" maxlength="64" bind:value={renameTitle} />
                <button type="submit" class="small" disabled={busy || !renameTitle.trim()}>
                  ОК
                </button>
                <button type="button" class="small ghost" onclick={() => (renameId = null)}>
                  Отмена
                </button>
              </form>
            {:else}
              <span class="pack-title" title={pack.title}>{pack.title}</span>
              <span class="count">{pack.stickers.length}</span>
              {#if pack.hidden}
                <span class="badge">скрыт</span>
              {/if}
            {/if}
          </div>
          <div class="pack-actions">
            <button type="button" class="small" onclick={() => chooseFile(pack.id)}>
              Добавить
            </button>
            <button type="button" class="small" onclick={() => startRename(pack)}>
              Переименовать
            </button>
            <button type="button" class="small" onclick={() => void toggleHidden(pack)}>
              {pack.hidden ? 'Показать' : 'Скрыть'}
            </button>
            <button type="button" class="small danger" onclick={() => void removePack(pack)}>
              Удалить
            </button>
          </div>
          {#if pack.stickers.length > 0}
            <div class="mini-grid">
              {#each pack.stickers as sticker (sticker.id)}
                <div class="mini">
                  {#if urls[sticker.id]}
                    <img src={urls[sticker.id]} alt="" loading="lazy" />
                  {:else}
                    <span class="mini-load">…</span>
                  {/if}
                  <button
                    type="button"
                    class="remove"
                    title="Удалить стикер"
                    aria-label="Удалить стикер"
                    onclick={() => void removeSticker(pack, sticker)}
                  >
                    <Icon name="close" size={12} />
                  </button>
                </div>
              {/each}
            </div>
          {/if}
        </section>
      {/each}

      {#if packs.length === 0}
        <p class="empty">Наборов пока нет. Создайте первый.</p>
      {/if}
      <button type="button" class="small create-more" onclick={() => (creating = true)}>
        Создать набор
      </button>
    </div>
  {:else if status === 'loading'}
    <p class="empty">Загрузка…</p>
  {:else if status === 'error'}
    <p class="empty">{error || 'Не удалось загрузить стикеры'}</p>
  {:else if !active}
    <div class="empty-block">
      <p class="empty">Стикеров пока нет.</p>
      <button type="button" class="primary" onclick={() => (creating = true)}>
        Создать набор
      </button>
    </div>
  {:else}
    <div class="grid">
      {#each active.stickers as sticker (sticker.id)}
        <button
          type="button"
          class="sticker"
          class:sending={sendingId === sticker.id}
          title="Отправить стикер"
          aria-label="Отправить стикер"
          disabled={busy}
          onclick={() => void send(sticker)}
        >
          {#if urls[sticker.id]}
            <img src={urls[sticker.id]} alt="" loading="lazy" />
          {:else}
            <span class="load">…</span>
          {/if}
        </button>
      {/each}
      <button
        type="button"
        class="add"
        title="Добавить стикер"
        aria-label="Добавить стикер"
        onclick={() => chooseFile(active.id)}
      >
        <Icon name="plus" size={20} />
        <span>Добавить</span>
      </button>
    </div>
    {#if active.stickers.length === 0}
      <p class="empty">В наборе «{active.title}» пока нет стикеров.</p>
    {/if}
  {/if}
</div>

<input
  bind:this={fileInput}
  class="file-input"
  type="file"
  accept="image/png,image/webp"
  onchange={onFile}
/>

{#if editorFile}
  <StickerEditor
    file={editorFile}
    onclose={() => {
      editorFile = null;
      uploadPackId = null;
    }}
    onsave={saveEditor}
  />
{/if}

<style>
  .packs {
    display: flex;
    flex-direction: column;
    gap: 8px;
    height: 100%;
    min-height: 0;
    padding: 8px;
    overflow: hidden;
  }

  .head {
    display: flex;
    flex: none;
    align-items: center;
    gap: 6px;
    min-width: 0;
  }

  .chips {
    display: flex;
    flex: 1;
    gap: 4px;
    min-width: 0;
    padding-bottom: 2px;
    overflow-x: auto;
    scrollbar-width: thin;
  }

  .chip {
    flex: none;
    max-width: 140px;
    padding: 4px 9px;
    overflow: hidden;
    border: 1px solid transparent;
    border-radius: 999px;
    background: color-mix(in srgb, var(--text) 6%, transparent);
    color: var(--muted);
    font-size: 12px;
    text-overflow: ellipsis;
    white-space: nowrap;
    cursor: pointer;
  }

  .chip.active {
    border-color: color-mix(in srgb, var(--accent) 45%, transparent);
    background: color-mix(in srgb, var(--accent) 14%, transparent);
    color: var(--text);
  }

  .title {
    color: var(--muted);
    font-size: 12px;
    font-weight: 600;
  }

  .icon {
    display: inline-flex;
    flex: none;
    align-items: center;
    justify-content: center;
    width: 26px;
    height: 26px;
    border: 0;
    border-radius: 7px;
    background: none;
    color: var(--muted);
    cursor: pointer;
  }

  .icon:hover {
    background: color-mix(in srgb, var(--text) 8%, transparent);
    color: var(--text);
  }

  .create,
  .rename {
    display: flex;
    flex: none;
    gap: 4px;
    align-items: center;
  }

  .create input,
  .rename input {
    flex: 1;
    min-width: 0;
    padding: 5px 8px;
    border: 1px solid var(--border);
    border-radius: 7px;
    background: var(--surface-2);
    color: var(--text);
    font-size: 12px;
  }

  .small {
    padding: 4px 8px;
    border: 1px solid var(--border);
    border-radius: 7px;
    background: var(--surface-2);
    color: var(--text);
    font-size: 11.5px;
    cursor: pointer;
  }

  .small:disabled {
    opacity: 0.5;
    cursor: default;
  }

  .small.ghost {
    border-color: transparent;
    background: none;
    color: var(--muted);
  }

  .small.danger {
    color: var(--danger);
    border-color: color-mix(in srgb, var(--danger) 35%, var(--border));
  }

  .primary {
    padding: 7px 14px;
    border: 1px solid var(--accent);
    border-radius: 8px;
    background: var(--accent);
    color: var(--accent-text);
    font-size: 12.5px;
    cursor: pointer;
  }

  .grid {
    display: grid;
    flex: 1;
    grid-template-columns: repeat(auto-fill, minmax(84px, 1fr));
    gap: 6px;
    min-height: 0;
    align-content: start;
    overflow-y: auto;
  }

  .sticker {
    display: grid;
    place-items: center;
    aspect-ratio: 1;
    padding: 6px;
    border: 1px solid transparent;
    border-radius: 10px;
    background: none;
    cursor: pointer;
  }

  .sticker:hover:not(:disabled) {
    border-color: var(--border);
    background: color-mix(in srgb, var(--text) 5%, transparent);
  }

  .sticker.sending {
    opacity: 0.5;
  }

  .sticker img {
    max-width: 100%;
    max-height: 100%;
    object-fit: contain;
  }

  .load,
  .mini-load {
    color: var(--muted);
    font-size: 12px;
  }

  .mini-load {
    display: grid;
    place-items: center;
    width: 100%;
    height: 100%;
    font-size: 10px;
  }

  .add {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 3px;
    aspect-ratio: 1;
    border: 1px dashed var(--border);
    border-radius: 10px;
    background: none;
    color: var(--muted);
    font-size: 11px;
    cursor: pointer;
  }

  .add:hover {
    color: var(--text);
    border-color: color-mix(in srgb, var(--accent) 45%, var(--border));
  }

  .manager {
    display: flex;
    flex: 1;
    flex-direction: column;
    gap: 8px;
    min-height: 0;
    overflow-y: auto;
  }

  .pack-row {
    display: flex;
    flex-direction: column;
    gap: 5px;
    padding: 7px;
    border: 1px solid var(--border);
    border-radius: 10px;
  }

  .pack-row.hidden {
    opacity: 0.75;
  }

  .pack-head {
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
  }

  .pack-title {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    font-size: 12.5px;
    font-weight: 600;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .count,
  .badge {
    flex: none;
    color: var(--muted);
    font-size: 11px;
  }

  .badge {
    padding: 1px 6px;
    border-radius: 999px;
    background: color-mix(in srgb, var(--text) 7%, transparent);
  }

  .pack-actions {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
  }

  .mini-grid {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
  }

  .mini {
    position: relative;
    width: 44px;
    height: 44px;
  }

  .mini img {
    width: 100%;
    height: 100%;
    object-fit: contain;
  }

  .remove {
    position: absolute;
    top: -4px;
    right: -4px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 17px;
    height: 17px;
    border: 1px solid var(--border);
    border-radius: 50%;
    background: var(--surface);
    color: var(--danger);
    cursor: pointer;
  }

  .error {
    flex: none;
    margin: 0;
    color: var(--danger);
    font-size: 11.5px;
  }

  .empty {
    margin: 0;
    padding: 10px 4px;
    color: var(--muted);
    font-size: 12px;
    text-align: center;
  }

  .empty-block {
    display: flex;
    flex: 1;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 8px;
  }

  .create-more {
    align-self: flex-start;
  }

  .file-input {
    display: none;
  }
</style>
