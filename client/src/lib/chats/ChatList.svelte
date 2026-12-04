<script lang="ts">
  import Avatar from '../Avatar.svelte';
  import Icon from '../Icon.svelte';
  import { chats } from '../chats.svelte';
  import { contacts } from '../contacts.svelte';
  import { layout } from '../layout.svelte';
  import { formatTime } from '../time';
  import type { Conversation, UserFolder } from '../types';
  import InviteDialog from '../profile/InviteDialog.svelte';
  import NewGroupDialog from './NewGroupDialog.svelte';

  let menuId = $state<string | null>(null);
  let menuPos = $state<{ top: number; left: number } | null>(null);
  let folderMenuId = $state<string | null>(null);
  let folderMenuPos = $state<{ top: number; left: number } | null>(null);
  let addMenuPos = $state<{ top: number; left: number } | null>(null);
  let inviteOpen = $state(false);

  let adding = $state(false);
  let newFolderName = $state('');
  let newFolderInput = $state<HTMLInputElement | null>(null);

  let editingFolderId = $state<string | null>(null);
  let editingName = $state('');
  let renameInput = $state<HTMLInputElement | null>(null);
  let groupOpen = $state(false);

  const menuConversation = $derived(
    chats.filtered.find((conversation) => conversation.id === menuId) ?? null,
  );
  const folderMenu = $derived(
    chats.folders.find((folder) => folder.id === folderMenuId) ?? null,
  );
  /** Свёрнутая полоса иконок вместо списка — только desktop. */
  const collapsed = $derived(layout.sidebarCollapsed && !layout.isMobile);

  function placeMenu(anchor: HTMLElement, width: number, height: number) {
    const rect = anchor.getBoundingClientRect();
    const gap = 4;
    const top =
      rect.bottom + gap + height > window.innerHeight
        ? Math.max(8, rect.top - height - gap)
        : rect.bottom + gap;
    const left = Math.min(
      Math.max(8, rect.right - width),
      window.innerWidth - width - 8,
    );
    return { top, left };
  }

  function closeMenus(): void {
    menuId = null;
    menuPos = null;
    folderMenuId = null;
    folderMenuPos = null;
    addMenuPos = null;
  }

  function toggleAddMenu(event: MouseEvent): void {
    event.stopPropagation();
    const open = addMenuPos !== null;
    menuId = null;
    menuPos = null;
    folderMenuId = null;
    folderMenuPos = null;
    addMenuPos = open
      ? null
      : placeMenu(event.currentTarget as HTMLElement, 184, 116);
  }

  function openContacts(): void {
    addMenuPos = null;
    contacts.show();
  }

  function openInvite(): void {
    addMenuPos = null;
    inviteOpen = true;
  }

  function toggleMenu(id: string, event: MouseEvent): void {
    event.stopPropagation();

    if (menuId === id) {
      closeMenus();
      return;
    }

    menuPos = placeMenu(event.currentTarget as HTMLElement, 160, 76);
    folderMenuId = null;
    folderMenuPos = null;
    addMenuPos = null;
    menuId = id;
  }

  function openFolderMenu(id: string, event: MouseEvent): void {
    event.preventDefault();
    event.stopPropagation();

    if (folderMenuId === id) {
      closeMenus();
      return;
    }

    folderMenuPos = placeMenu(event.currentTarget as HTMLElement, 170, 76);
    menuId = null;
    menuPos = null;
    addMenuPos = null;
    folderMenuId = id;
  }

  function archive(conversation: Conversation, event: MouseEvent): void {
    event.stopPropagation();
    chats.toggleArchive(conversation.id);
    closeMenus();
  }

  function askDelete(conversation: Conversation, event: MouseEvent): void {
    event.stopPropagation();
    chats.askDelete(conversation.id);
    closeMenus();
  }

  function startAdd(): void {
    closeMenus();
    adding = true;
    newFolderName = '';
  }

  function finishAdd(): void {
    if (chats.createFolder(newFolderName)) {
      adding = false;
      newFolderName = '';
    }
  }

  function cancelAdd(): void {
    adding = false;
    newFolderName = '';
  }

  function startRename(folder: UserFolder, event: MouseEvent): void {
    event.stopPropagation();
    closeMenus();
    editingFolderId = folder.id;
    editingName = folder.name;
  }

  function finishRename(): void {
    if (!editingFolderId) return;
    if (chats.renameFolder(editingFolderId, editingName)) {
      editingFolderId = null;
      editingName = '';
    }
  }

  function cancelRename(): void {
    editingFolderId = null;
    editingName = '';
  }

  function deleteFolder(id: string, event: MouseEvent): void {
    event.stopPropagation();
    chats.deleteFolder(id);
    closeMenus();
  }

  function onAddKeydown(event: KeyboardEvent): void {
    event.stopPropagation();
    if (event.key === 'Enter') {
      event.preventDefault();
      finishAdd();
    } else if (event.key === 'Escape') {
      event.preventDefault();
      cancelAdd();
    }
  }

  function onRenameKeydown(event: KeyboardEvent): void {
    event.stopPropagation();
    if (event.key === 'Enter') {
      event.preventDefault();
      finishRename();
    } else if (event.key === 'Escape') {
      event.preventDefault();
      cancelRename();
    }
  }

  function onKeydown(event: KeyboardEvent): void {
    if (event.key !== 'Escape' || chats.pendingDelete) return;
    if (adding) {
      cancelAdd();
      return;
    }
    if (editingFolderId) {
      cancelRename();
      return;
    }
    closeMenus();
  }

  $effect(() => {
    if (adding) newFolderInput?.focus();
  });

  $effect(() => {
    if (editingFolderId) {
      renameInput?.focus();
      renameInput?.select();
    }
  });
</script>

<svelte:window onclick={closeMenus} onkeydown={onKeydown} onresize={closeMenus} />

<aside
  class="list"
  class:compact={layout.compact}
  class:collapsed
  aria-label="Список диалогов"
>
  <header class="list-head">
    {#if !layout.isMobile}
      <button
        type="button"
        class="collapse-btn"
        title={collapsed ? 'Развернуть панель' : 'Свернуть панель'}
        aria-label={collapsed ? 'Развернуть боковую панель' : 'Свернуть боковую панель'}
        aria-expanded={!collapsed}
        onclick={() => layout.toggleSidebar()}
      >
        <span class="chev" class:flipped={collapsed} aria-hidden="true">
          <Icon name="back" size={16} />
        </span>
      </button>
    {/if}
    <h1>Чаты</h1>
    <div class="head-actions">
      <span class="count num">{chats.filtered.length}</span>
      <button
        type="button"
        class="search-open"
        title="Поиск по сообщениям (Ctrl+K)"
        aria-label="Поиск по сообщениям"
        onclick={() => {
          closeMenus();
          chats.openSearch();
        }}
      >
        <Icon name="search" size={16} />
      </button>
      <button
        type="button"
        class="new-group"
        title="Новая группа"
        aria-label="Новая группа"
        onclick={() => {
          closeMenus();
          groupOpen = true;
        }}
      >
        <Icon name="users" size={16} />
      </button>
      <button
        type="button"
        class="add-contact"
        class:open={addMenuPos !== null}
        title="Добавить"
        aria-label="Добавить"
        aria-expanded={addMenuPos !== null}
        onclick={toggleAddMenu}
      >
        <Icon name="plus" size={16} />
      </button>
    </div>
  </header>

  {#if addMenuPos}
    <div
      class="menu add-menu"
      role="menu"
      tabindex="-1"
      style:top="{addMenuPos.top}px"
      style:left="{addMenuPos.left}px"
    >
      <button type="button" class="menu-item" role="menuitem" onclick={openContacts}>
        <Icon name="user" size={14} />
        Добавить контакт
      </button>
      <button
        type="button"
        class="menu-item"
        role="menuitem"
        onclick={() => {
          closeMenus();
          void chats.openSaved();
        }}
      >
        <Icon name="bookmark" size={14} />
        Избранное
      </button>
      <button type="button" class="menu-item" role="menuitem" onclick={openInvite}>
        <Icon name="plus" size={14} />
        Пригласить друга
      </button>
    </div>
  {/if}

  <nav class="folders" aria-label="Папки">
    <button
      type="button"
      class="folder"
      class:active={chats.folder === 'all'}
      aria-pressed={chats.folder === 'all'}
      onclick={() => chats.setFolder('all')}
    >
      Все
      {#if chats.unreadTotal > 0}
        <span class="folder-count num">{chats.unreadTotal}</span>
      {/if}
    </button>

    {#each chats.folders as folder (folder.id)}
      <div class="folder-wrap" class:active={chats.folder === folder.id}>
        {#if editingFolderId === folder.id}
          <input
            bind:this={renameInput}
            bind:value={editingName}
            class="folder-input"
            maxlength="24"
            aria-label="Новое имя папки"
            onclick={(event) => event.stopPropagation()}
            onkeydown={onRenameKeydown}
          />
        {:else}
          <button
            type="button"
            class="folder"
            aria-pressed={chats.folder === folder.id}
            onclick={() => {
              closeMenus();
              chats.setFolder(folder.id);
            }}
            oncontextmenu={(event) => openFolderMenu(folder.id, event)}
          >
            {folder.name}
          </button>
          <button
            type="button"
            class="folder-more"
            class:open={folderMenuId === folder.id}
            title="Действия с папкой"
            aria-label="Действия с папкой: {folder.name}"
            aria-haspopup="menu"
            aria-expanded={folderMenuId === folder.id}
            onclick={(event) => openFolderMenu(folder.id, event)}
          >
            <Icon name="more" size={14} />
          </button>
        {/if}
      </div>
    {/each}

    <button
      type="button"
      class="folder"
      class:active={chats.folder === 'archive'}
      aria-pressed={chats.folder === 'archive'}
      onclick={() => chats.setFolder('archive')}
    >
      Архив
    </button>

    {#if adding}
      <input
        bind:this={newFolderInput}
        bind:value={newFolderName}
        class="folder-input add-input"
        maxlength="24"
        placeholder="Название"
        aria-label="Имя новой папки"
        onclick={(event) => event.stopPropagation()}
        onkeydown={onAddKeydown}
      />
    {:else}
      <button
        type="button"
        class="add-folder"
        title="Создать папку"
        aria-label="Создать папку"
        onclick={startAdd}
      >
        <Icon name="plus" size={14} />
      </button>
    {/if}
  </nav>

  <div class="rows scroll-area" onscroll={closeMenus}>
    {#if chats.loading && chats.conversations.length === 0}
      <p class="folder-empty">Загрузка…</p>
    {:else if chats.conversations.length === 0 && chats.error}
      <div class="list-empty">
        <p class="empty-title">Не удалось загрузить чаты</p>
        <p class="empty-text">{chats.error.message}</p>
        <button
          type="button"
          class="empty-add"
          onclick={() => void chats.loadConversations()}
        >
          Повторить
        </button>
      </div>
    {:else if chats.conversations.length === 0}
      <div class="list-empty">
        <p class="empty-title">Пока нет чатов</p>
        <p class="empty-text">Добавьте контакт по @нику или коду.</p>
        <button type="button" class="empty-add" onclick={() => contacts.show()}>
          Добавить контакт
        </button>
      </div>
    {:else if chats.filtered.length === 0}
      <p class="folder-empty">В этой папке нет чатов</p>
    {:else}
      {#each chats.filtered as conversation (conversation.id)}
        <div class="row" class:active={chats.activeId === conversation.id}>
          <button
            type="button"
            class="row-main"
            aria-current={chats.activeId === conversation.id ? 'true' : undefined}
            onclick={() => chats.select(conversation.id)}
          >
            {#if conversation.saved}
              <span class="avatar-saved" aria-hidden="true">
                <Icon name="bookmark" size={18} />
              </span>
            {:else}
              <Avatar initials={conversation.initials} size={36} src={conversation.avatarUrl} />
            {/if}
            <span class="body">
              <span class="top">
                {#if conversation.kind === 'group'}
                  <span class="kind" title="Группа" aria-label="Группа">
                    <Icon name="users" size={12} />
                  </span>
                {/if}
                <span class="name">{conversation.name}</span>
                {#if conversation.updatedAt}
                  <span class="time num">{formatTime(conversation.updatedAt)}</span>
                {/if}
              </span>
              <span class="bottom">
                {#if conversation.typing}
                  <span class="preview typing">печатает…</span>
                {:else}
                  <span class="preview">{conversation.preview}</span>
                {/if}
                {#if conversation.unread > 0 && !conversation.saved}
                  <span class="badge num">{conversation.unread}</span>
                {/if}
              </span>
            </span>
          </button>

          <button
            type="button"
            class="more"
            class:open={menuId === conversation.id}
            title="Действия с чатом"
            aria-label="Действия с чатом: {conversation.name}"
            aria-haspopup="menu"
            aria-expanded={menuId === conversation.id}
            onclick={(event) => toggleMenu(conversation.id, event)}
          >
            <Icon name="more" size={16} />
          </button>
        </div>
      {/each}
    {/if}
  </div>

  {#if menuConversation && menuPos}
    <div
      class="menu"
      role="menu"
      aria-label="Действия с чатом"
      style:top="{menuPos.top}px"
      style:left="{menuPos.left}px"
    >
      <button
        type="button"
        role="menuitem"
        class="menu-item"
        onclick={(event) => archive(menuConversation, event)}
      >
        {menuConversation.archived ? 'Вернуть из архива' : 'В архив'}
      </button>
      <button
        type="button"
        role="menuitem"
        class="menu-item danger"
        onclick={(event) => askDelete(menuConversation, event)}
      >
        Удалить
      </button>
    </div>
  {/if}

  {#if folderMenu && folderMenuPos}
    <div
      class="menu"
      role="menu"
      aria-label="Действия с папкой"
      style:top="{folderMenuPos.top}px"
      style:left="{folderMenuPos.left}px"
    >
      <button
        type="button"
        role="menuitem"
        class="menu-item"
        onclick={(event) => startRename(folderMenu, event)}
      >
        Переименовать
      </button>
      <button
        type="button"
        role="menuitem"
        class="menu-item danger"
        onclick={(event) => deleteFolder(folderMenu.id, event)}
      >
        Удалить папку
      </button>
    </div>
  {/if}
</aside>

{#if groupOpen}
  <NewGroupDialog onclose={() => (groupOpen = false)} />
{/if}

{#if inviteOpen}
  <InviteDialog onclose={() => (inviteOpen = false)} />
{/if}

<style>
  .list {
    display: flex;
    flex: 1 1 auto;
    flex-direction: column;
    width: 100%;
    min-width: 0;
    min-height: 0;
    background: transparent;
  }

  .list.compact {
    width: 100%;
    background: var(--surface);
  }

  .list-head {
    display: flex;
    flex: none;
    align-items: center;
    gap: 8px;
    height: var(--header);
    padding: 0 12px 0 8px;
    border-bottom: 1px solid var(--border);
  }

  .collapse-btn {
    display: inline-flex;
    flex: none;
    align-items: center;
    justify-content: center;
    width: 32px;
    height: 32px;
    border-radius: var(--radius);
    color: var(--muted);
    transition:
      background-color var(--t) var(--ease),
      color var(--t) var(--ease);
  }

  .collapse-btn:hover {
    background: var(--surface-2);
    color: var(--text);
  }

  .chev {
    display: inline-flex;
    transition: transform 180ms var(--ease);
  }

  .chev.flipped {
    transform: rotate(180deg);
  }

  h1 {
    margin: 0 auto 0 0;
    font-size: 16px;
    font-weight: 600;
    letter-spacing: -0.01em;
    line-height: 1.2;
  }

  .head-actions {
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .count {
    color: var(--muted);
    font-size: 12px;
    font-weight: 500;
  }

  .add-contact,
  .new-group,
  .search-open {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 28px;
    height: 28px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    color: var(--muted);
    transition:
      background-color var(--t) var(--ease),
      color var(--t) var(--ease);
  }

  .add-contact:hover,
  .add-contact.open,
  .new-group:hover,
  .search-open:hover {
    background: var(--surface-2);
    color: var(--text);
  }

  .folders {
    display: flex;
    flex: none;
    gap: 10px;
    align-items: center;
    height: var(--folder-bar);
    padding: 0 12px;
    border-bottom: 1px solid var(--border);
    overflow-x: auto;
    overflow-y: hidden;
    scrollbar-width: none;
  }

  .folders::-webkit-scrollbar {
    display: none;
  }

  .folder {
    position: relative;
    display: inline-flex;
    flex: none;
    align-items: center;
    gap: 4px;
    height: 100%;
    padding: 0;
    color: var(--muted);
    font-size: 12px;
    font-weight: 500;
    line-height: 1;
    white-space: nowrap;
    transition: color var(--t) var(--ease);
  }

  .folder:hover {
    color: var(--text);
  }

  .folder.active {
    color: var(--text);
  }

  .folder.active::after {
    position: absolute;
    right: 0;
    bottom: -1px;
    left: 0;
    height: 2px;
    background: var(--accent);
    content: '';
  }

  .folder-wrap {
    position: relative;
    display: flex;
    flex: none;
    align-items: center;
    gap: 2px;
    height: 100%;
  }

  .folder-wrap.active {
    color: var(--text);
  }

  .folder-wrap.active .folder {
    color: var(--text);
  }

  .folder-wrap.active::after {
    position: absolute;
    right: 0;
    bottom: -1px;
    left: 0;
    height: 2px;
    background: var(--accent);
    content: '';
  }

  .folder-more {
    display: inline-flex;
    flex: none;
    align-items: center;
    justify-content: center;
    width: 16px;
    height: 24px;
    color: var(--muted);
    opacity: 0;
    transition: opacity var(--t) var(--ease);
  }

  .folder-wrap:hover .folder-more,
  .folder-wrap:focus-within .folder-more,
  .folder-more.open {
    opacity: 1;
  }

  .folder-more:hover {
    color: var(--text);
  }

  .folder-count {
    color: color-mix(in srgb, var(--accent) 76%, var(--text));
    font-size: 11px;
    font-weight: 600;
  }

  .add-folder {
    display: inline-flex;
    flex: none;
    align-items: center;
    justify-content: center;
    width: 24px;
    height: 24px;
    margin-left: 2px;
    border: 1px solid var(--border);
    border-radius: 6px;
    color: var(--muted);
    transition:
      border-color var(--t) var(--ease),
      color var(--t) var(--ease);
  }

  .add-folder:hover {
    border-color: var(--muted);
    color: var(--text);
  }

  .folder-input {
    flex: none;
    width: 108px;
    height: 24px;
    padding: 0 6px;
    border: 1px solid var(--accent);
    border-radius: 6px;
    background: var(--surface-2);
    color: var(--text);
    font-size: 12px;
    font-weight: 500;
    outline: none;
  }

  .folder-input::placeholder {
    color: var(--muted);
  }

  .add-input {
    width: 120px;
  }

  .rows {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
  }

  .folder-empty {
    margin: 0;
    padding: 24px 16px;
    color: var(--muted);
    font-size: 13px;
    text-align: center;
  }

  .list-empty {
    display: flex;
    flex-direction: column;
    gap: 8px;
    align-items: center;
    padding: 32px 20px;
    text-align: center;
  }

  .empty-title {
    margin: 0;
    font-size: 14px;
    font-weight: 600;
  }

  .empty-text {
    margin: 0;
    color: var(--muted);
    font-size: 13px;
  }

  .empty-add {
    height: 32px;
    margin-top: 4px;
    padding: 0 12px;
    border: 1px solid color-mix(in srgb, var(--accent) 40%, transparent);
    border-radius: var(--radius);
    color: var(--accent);
    font-size: 12px;
    font-weight: 600;
  }

  .empty-add:hover {
    background: color-mix(in srgb, var(--accent) 12%, transparent);
  }

  .row {
    position: relative;
    display: flex;
    height: var(--row);
    border-bottom: 1px solid color-mix(in srgb, var(--border) 42%, transparent);
    color: var(--text);
    transition: background-color var(--t) var(--ease);
  }

  .row::before {
    position: absolute;
    top: 10px;
    bottom: 10px;
    left: 0;
    width: 3px;
    border-radius: 0 3px 3px 0;
    background: var(--accent);
    content: '';
    opacity: 0;
    transform: scaleY(0.35);
    transition:
      opacity var(--t) var(--ease),
      transform var(--t) var(--ease);
  }

  .row.active {
    background: color-mix(in srgb, var(--accent) 9%, var(--surface));
  }

  .row.active::before {
    opacity: 1;
    transform: scaleY(1);
  }

  @media (hover: hover) {
    .row:hover:not(.active) {
      background: color-mix(in srgb, var(--text) 4%, var(--surface));
    }
  }

  .row-main {
    display: flex;
    flex: 1;
    align-items: center;
    gap: 12px;
    min-width: 0;
    padding: 0 16px;
    color: var(--text);
    text-align: left;
  }

  .avatar-saved {
    display: inline-flex;
    flex: none;
    align-items: center;
    justify-content: center;
    width: 36px;
    height: 36px;
    border: 1px solid color-mix(in srgb, var(--accent) 45%, var(--border));
    border-radius: 50%;
    background: color-mix(in srgb, var(--accent) 12%, var(--surface));
    color: var(--accent);
  }

  .body {
    display: flex;
    flex: 1;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }

  .top,
  .bottom {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
  }

  .name {
    flex: 1;
    overflow: hidden;
    font-size: 14px;
    font-weight: 500;
    line-height: 1.3;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .kind {
    display: inline-flex;
    flex: none;
    align-items: center;
    justify-content: center;
    color: var(--muted);
  }

  .row:has(.badge) .name {
    font-weight: 600;
  }

  .time {
    flex: none;
    color: var(--muted);
    font-size: 12px;
    font-weight: 500;
    transition: opacity var(--t) var(--ease);
  }

  @media (hover: hover) {
    .row:hover .time,
    .row:focus-within .time {
      opacity: 0;
    }
  }

  .preview {
    flex: 1;
    overflow: hidden;
    color: var(--muted);
    font-size: 13px;
    font-weight: 400;
    line-height: 1.3;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .preview.typing {
    color: color-mix(in srgb, var(--accent) 76%, var(--text));
  }

  .badge {
    display: inline-flex;
    flex: none;
    align-items: center;
    justify-content: center;
    min-width: 19px;
    height: 19px;
    padding: 0 6px;
    border-radius: 10px;
    background: var(--accent);
    color: var(--accent-text);
    font-size: 11px;
    font-weight: 600;
    line-height: 1;
    box-shadow: 0 0 0 2px var(--surface);
  }

  .more {
    position: absolute;
    top: 8px;
    right: 8px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 24px;
    height: 24px;
    border: 1px solid transparent;
    border-radius: 6px;
    color: var(--muted);
    opacity: 0;
    pointer-events: none;
    transition:
      opacity var(--t) var(--ease),
      background-color var(--t) var(--ease),
      color var(--t) var(--ease);
  }

  .row:hover .more,
  .row:focus-within .more,
  .more.open {
    opacity: 1;
    pointer-events: auto;
  }

  .more:hover,
  .more.open {
    border-color: var(--border);
    background: var(--surface);
    color: var(--text);
  }

  .menu {
    position: fixed;
    z-index: 50;
    display: flex;
    flex-direction: column;
    min-width: 176px;
    padding: 5px;
    border: 1px solid var(--border);
    border-radius: var(--radius-card);
    background: var(--surface);
    box-shadow: var(--shadow-menu);
  }

  .menu-item {
    height: 34px;
    padding: 0 10px;
    border-radius: 8px;
    color: var(--text);
    font-size: 13px;
    font-weight: 500;
    text-align: left;
    transition: background-color var(--t) var(--ease);
  }

  .add-menu .menu-item {
    display: flex;
    align-items: center;
    gap: 8px;
  }

  @media (hover: hover) {
    .menu-item:hover {
      background: color-mix(in srgb, var(--text) 6%, var(--surface));
    }
  }

  .menu-item.danger {
    color: var(--danger);
  }

  @media (max-width: 720px) {
    .list-head {
      height: 52px;
      padding: 0 12px;
    }

    h1 {
      font-size: 15px;
    }

    .add-contact,
    .new-group {
      width: 44px;
      height: 44px;
    }

    .folders {
      height: 48px;
      padding: 0 10px;
    }

    .folder {
      min-height: 44px;
    }

    .folder-more {
      width: 44px;
      height: 44px;
      opacity: 1;
    }

    .add-folder {
      width: 44px;
      height: 44px;
    }

    .folder-input {
      height: 44px;
    }

    .row-main {
      padding-right: 52px;
    }

    .more {
      top: 10px;
      right: 4px;
      width: 44px;
      height: 44px;
      opacity: 1;
      pointer-events: auto;
    }

    .menu-item {
      height: 44px;
    }

    .empty-add {
      height: 44px;
    }
  }

  /* Свёрнутая панель: шапка столбиком, только иконки быстрых действий. */
  .list.collapsed {
    flex: none;
    align-items: center;
    padding-top: 4px;
  }

  .list.collapsed .list-head {
    flex-direction: column;
    gap: 6px;
    width: 100%;
    height: auto;
    padding: 0;
    border-bottom: 0;
  }

  .list.collapsed h1,
  .list.collapsed .count,
  .list.collapsed .folders,
  .list.collapsed .rows {
    display: none;
  }

  .list.collapsed .head-actions {
    flex-direction: column;
    gap: 6px;
    width: 100%;
  }

  .list.collapsed .collapse-btn,
  .list.collapsed .head-actions button {
    width: 40px;
    height: 40px;
    margin: 0 auto;
  }
</style>
