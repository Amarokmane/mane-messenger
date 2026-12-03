<script lang="ts">
  import { onDestroy, tick } from 'svelte';
  import Avatar from '../Avatar.svelte';
  import Icon from '../Icon.svelte';
  import { chats } from '../chats.svelte';
  import { contacts } from '../contacts.svelte';
  import { layout } from '../layout.svelte';
  import type { DeleteScope } from '../transport';
  import { dayKey, formatDay, formatLastSeen, formatMonthYear } from '../time';
  import type { Message } from '../types';
  import Composer from './Composer.svelte';
  import ForwardDialog from './ForwardDialog.svelte';
  import MessageBubble from './MessageBubble.svelte';
  import MessageMenu from './MessageMenu.svelte';
  import SelectionBar from './SelectionBar.svelte';
  import { copyTextOf, copyToClipboard, forwardBatchOf } from './message-meta';

  type ThreadItem =
    | { kind: 'single'; message: Message }
    | { kind: 'batch'; key: string; messages: Message[] };

  interface DayGroup {
    key: number;
    label: string;
    items: ThreadItem[];
  }

  function firstMessageOf(item: ThreadItem): Message {
    return item.kind === 'single' ? item.message : item.messages[0];
  }

  /** Первое входящее подряд: у остальных серии аватар и имя скрываются. */
  function startsPeerSeries(items: ThreadItem[], index: number): boolean {
    const current = items[index];
    if (!current || firstMessageOf(current).own) return true;
    const previous = items[index - 1];
    if (!previous) return true;
    const previousLast =
      previous.kind === 'single'
        ? previous.message
        : previous.messages[previous.messages.length - 1];
    return previousLast.own;
  }

  let scroller = $state<HTMLDivElement | null>(null);
  let focusSignal = $state(0);
  let newCount = $state(0);

  let msgMenu = $state<{ messages: Message[]; x: number; y: number } | null>(null);
  let deleteTarget = $state<{ messages: Message[]; scope: DeleteScope } | null>(null);
  let deleteBusy = $state(false);
  let deleteError = $state('');

  let forward = $state<{ ids: string[] } | null>(null);
  let forwardBusy = $state(false);
  let forwardError = $state('');

  let selectionMode = $state(false);
  let selectedIds = $state<string[]>([]);
  let highlightId = $state<string | null>(null);
  let highlightTimer: number | null = null;

  let lastConversation = '';
  let lastMessageId = '';

  const groups = $derived.by<DayGroup[]>(() => {
    const result: DayGroup[] = [];
    let batch: ThreadItem | null = null;

    for (const message of chats.activeMessages) {
      const key = dayKey(message.sentAt);
      let group = result[result.length - 1];

      if (!group || group.key !== key) {
        group = { key, label: formatDay(message.sentAt), items: [] };
        result.push(group);
        batch = null;
      }

      const batchId = forwardBatchOf(message);
      const batchKey = batchId ? `${batchId}:${message.own ? 'own' : 'peer'}` : null;

      if (batchKey && batch && batch.kind === 'batch' && batch.key === batchKey) {
        batch.messages.push(message);
        continue;
      }

      const item: ThreadItem = batchKey
        ? { kind: 'batch', key: batchKey, messages: [message] }
        : { kind: 'single', message };

      group.items.push(item);
      batch = item;
    }

    // Пачка из одного сообщения — обычный пересланный пузырь с подписью.
    for (const group of result) {
      group.items = group.items.map((item) =>
        item.kind === 'batch' && item.messages.length === 1
          ? { kind: 'single', message: item.messages[0] }
          : item,
      );
    }

    return result;
  });

  const selectedMessages = $derived(
    chats.activeMessages.filter((message) => selectedIds.includes(message.id)),
  );
  const canCopySelection = $derived(copyTextOf(selectedMessages).length > 0);

  function toggleProfile(): void {
    if (chats.profileOpen) chats.closeProfile();
    else chats.openProfile();
  }

  function writeMessage(): void {
    chats.closeProfile();
    focusSignal += 1;
    scrollToBottom();
  }

  function archiveConversation(): void {
    if (!chats.active) return;
    chats.toggleArchive(chats.active.id);
    chats.closeProfile();
  }

  function deleteConversation(): void {
    if (!chats.active) return;
    chats.askDelete(chats.active.id);
    chats.closeProfile();
  }

  function openMessageMenu(messages: Message[], point: { x: number; y: number }): void {
    const targets = messages.filter((message) => !message.id.startsWith('pending-'));
    if (targets.length === 0) return;
    msgMenu = { messages: targets, x: point.x, y: point.y };
  }

  function closeMessageMenu(): void {
    msgMenu = null;
  }

  function replyToMessage(message: Message): void {
    chats.setReply(message);
    msgMenu = null;
    writeMessage();
  }

  function copyMessages(messages: Message[]): void {
    const text = copyTextOf(messages);
    msgMenu = null;
    if (!text) return;
    void copyToClipboard(text);
  }

  function openForward(ids: string[]): void {
    if (ids.length === 0) return;
    forwardError = '';
    forward = { ids };
    msgMenu = null;
  }

  function startSelection(messages: Message[]): void {
    selectionMode = true;
    selectedIds = [...new Set(messages.map((message) => message.id))];
    msgMenu = null;
  }

  function toggleSelected(messages: Message[]): void {
    const ids = messages.map((message) => message.id);
    const allSelected = ids.every((id) => selectedIds.includes(id));

    if (allSelected) {
      selectedIds = selectedIds.filter((id) => !ids.includes(id));
    } else {
      selectedIds = [...new Set([...selectedIds, ...ids])];
    }
  }

  function exitSelection(): void {
    selectionMode = false;
    selectedIds = [];
  }

  function forwardSelection(): void {
    openForward(
      selectedMessages
        .filter((message) => !message.id.startsWith('pending-'))
        .map((message) => message.id),
    );
  }

  function copySelection(): void {
    if (!canCopySelection) return;
    void copyToClipboard(copyTextOf(selectedMessages));
  }

  async function pickForwardTarget(conversationId: string): Promise<void> {
    if (!forward || forwardBusy) return;

    forwardBusy = true;
    forwardError = '';

    try {
      await chats.forward(conversationId, forward.ids);
      forward = null;
      exitSelection();
    } catch (error) {
      forwardError =
        error instanceof Error && error.message
          ? error.message
          : 'Не удалось переслать сообщения.';
    } finally {
      forwardBusy = false;
    }
  }

  function askDeleteMessage(messages: Message[], scope: DeleteScope): void {
    if (messages.length === 0) return;
    deleteTarget = { messages, scope };
    msgMenu = null;
    deleteError = '';
  }

  function cancelDeleteMessage(): void {
    if (deleteBusy) return;
    deleteTarget = null;
    deleteError = '';
  }

  async function confirmDeleteMessage(): Promise<void> {
    if (!deleteTarget || deleteBusy) return;

    deleteBusy = true;
    deleteError = '';

    try {
      const ids = deleteTarget.messages.map((message) => message.id);
      for (const id of ids) {
        await chats.deleteMessage(id, deleteTarget.scope);
      }
      if (deleteTarget.scope === 'me') {
        selectedIds = selectedIds.filter((id) => !ids.includes(id));
      }
      deleteTarget = null;
    } catch {
      deleteError = 'Не удалось удалить сообщение.';
    } finally {
      deleteBusy = false;
    }
  }

  function cssEscape(value: string): string {
    if (typeof CSS !== 'undefined' && typeof CSS.escape === 'function') {
      return CSS.escape(value);
    }
    return value.replace(/["\\]/g, '\\$&');
  }

  function jumpTo(id: string): void {
    const root = scroller;
    if (!root || !id) return;

    const target = root.querySelector<HTMLElement>(
      `[data-message-id="${cssEscape(id)}"]`,
    );
    if (!target) return;

    target.scrollIntoView({ block: 'center', behavior: 'smooth' });
    highlightId = id;

    if (highlightTimer !== null) window.clearTimeout(highlightTimer);
    highlightTimer = window.setTimeout(() => {
      highlightId = null;
      highlightTimer = null;
    }, 1200);
  }

  function nearBottom(): boolean {
    const el = scroller;
    if (!el) return true;
    return el.scrollHeight - el.scrollTop - el.clientHeight < 80;
  }

  function scrollToBottom(smooth = false): void {
    newCount = 0;
    void tick().then(() => {
      const el = scroller;
      if (!el) return;
      el.scrollTo({ top: el.scrollHeight, behavior: smooth ? 'smooth' : 'auto' });
    });
  }

  async function onScroll(): Promise<void> {
    if (msgMenu) msgMenu = null;

    const el = scroller;
    if (!el) return;

    if (nearBottom()) newCount = 0;

    const conversation = chats.active;
    if (!conversation) return;
    if (!conversation.hasMore && conversation.prefetched.length === 0) return;
    if (conversation.loadingOlder) return;
    if (el.scrollTop >= 80) return;

    const prevHeight = el.scrollHeight;
    const prevTop = el.scrollTop;
    const added = await chats.loadOlder();
    if (!added) return;

    await tick();
    el.scrollTop = el.scrollHeight - prevHeight + prevTop;
  }

  function onWindowClick(event: MouseEvent): void {
    const target = event.target;
    const element = target instanceof Element ? target : null;

    if (msgMenu) {
      if (!element?.closest('[data-message-menu]')) closeMessageMenu();
    }

    if (!chats.profileOpen) return;
    if (element?.closest('.chat-identity, .profile-panel')) return;
    chats.closeProfile();
  }

  function onWindowKeydown(event: KeyboardEvent): void {
    if (event.key !== 'Escape') return;
    if (deleteTarget) {
      cancelDeleteMessage();
      return;
    }
    if (forward) {
      if (!forwardBusy) forward = null;
      return;
    }
    if (selectionMode) {
      exitSelection();
      return;
    }
    if (msgMenu) {
      closeMessageMenu();
      return;
    }
    if (chats.profileOpen) chats.closeProfile();
  }

  $effect(() => {
    if (!msgMenu) return;

    const close = () => {
      msgMenu = null;
    };

    window.addEventListener('scroll', close, true);
    window.addEventListener('resize', close);

    return () => {
      window.removeEventListener('scroll', close, true);
      window.removeEventListener('resize', close);
    };
  });

  $effect(() => {
    const conversation = chats.active;
    const messages = chats.activeMessages;
    const last = messages[messages.length - 1];
    const id = last?.id ?? '';

    if (!conversation) {
      lastConversation = '';
      lastMessageId = '';
      return;
    }

    if (conversation.id !== lastConversation) {
      lastConversation = conversation.id;
      lastMessageId = id;
      newCount = 0;
      msgMenu = null;
      forward = null;
      highlightId = null;
      exitSelection();
      scrollToBottom();
      void chats.open(conversation.id);
      return;
    }

    if (id && id !== lastMessageId) {
      lastMessageId = id;
      if (last.own || nearBottom()) scrollToBottom();
      else newCount += 1;
    }
  });

  onDestroy(() => {
    chats.closeProfile();
    if (highlightTimer !== null) window.clearTimeout(highlightTimer);
  });
</script>

<svelte:window onclick={onWindowClick} onkeydown={onWindowKeydown} />

{#if chats.active}
  <section class="chat" aria-label="Диалог с {chats.active.name}">
    <header class="chat-head">
      {#if layout.compact}
        <button
          type="button"
          class="back"
          title="Назад к списку"
          aria-label="Назад к списку диалогов"
          onclick={() => chats.back()}
        >
          <Icon name="back" size={20} />
        </button>
      {/if}

      <button
        type="button"
        class="chat-identity"
        title="Профиль собеседника"
        aria-label="Открыть профиль: {chats.active.name}"
        aria-expanded={chats.profileOpen}
        onclick={toggleProfile}
      >
        <Avatar
          initials={chats.active.initials}
          size={layout.isMobile ? 24 : 28}
          src={chats.active.avatarUrl}
        />
        <span class="who">
          <span class="name">{chats.active.name}</span>
          <span class="presence" class:typing={chats.active.typing}>
            <span class="dot" class:online={chats.active.online} aria-hidden="true"></span>
            {#if chats.active.typing}
              печатает…
            {:else if chats.active.peerDeleted}
              удалён
            {:else}
              {formatLastSeen(chats.active.lastSeen, chats.active.online)}
            {/if}
          </span>
        </span>
      </button>
    </header>

    {#if selectionMode}
      <SelectionBar
        count={selectedMessages.length}
        canCopy={canCopySelection}
        onforward={forwardSelection}
        oncopy={copySelection}
        oncancel={exitSelection}
      />
    {/if}

    <div class="thread">
      <div class="messages scroll-area" bind:this={scroller} onscroll={() => void onScroll()}>
        {#if chats.active.loadingOlder}
          <div class="load-older">Загрузка…</div>
        {:else if chats.active.loading && chats.active.messages.length === 0}
          <div class="load-older">Загрузка…</div>
        {/if}
        {#each groups as group (group.key)}
          {#if group.label}
            <div class="day" role="separator">
              <span>{group.label}</span>
            </div>
          {/if}
          {#each group.items as item, index (item.kind === 'single' ? item.message.id : item.key)}
            {#if item.kind === 'single'}
              <MessageBubble
                message={item.message}
                peerName={chats.active.name}
                peerAvatar={chats.active.avatarUrl}
                peerInitials={chats.active.initials}
                firstInGroup={startsPeerSeries(group.items, index)}
                selectionMode={selectionMode}
                selected={selectedIds.includes(item.message.id)}
                highlight={highlightId === item.message.id}
                onmenu={openMessageMenu}
                onselect={toggleSelected}
                onjump={jumpTo}
              />
            {:else}
              <MessageBubble
                message={item.messages[0]}
                batch={item.messages}
                peerName={chats.active.name}
                peerAvatar={chats.active.avatarUrl}
                peerInitials={chats.active.initials}
                firstInGroup={startsPeerSeries(group.items, index)}
                selectionMode={selectionMode}
                selected={item.messages.every((message) => selectedIds.includes(message.id))}
                highlight={item.messages.some((message) => message.id === highlightId)}
                onmenu={openMessageMenu}
                onselect={toggleSelected}
                onjump={jumpTo}
              />
            {/if}
          {/each}
        {/each}
      </div>

      {#if newCount > 0}
        <button type="button" class="jump" onclick={() => scrollToBottom(true)}>
          <Icon name="down" size={14} />
          {newCount} новых
        </button>
      {/if}
    </div>

    <Composer
      onSend={(text, attachments) => chats.send(text, attachments)}
      onTyping={() => chats.notifyTyping()}
      reply={chats.reply}
      onCancelReply={() => chats.clearReply()}
      {focusSignal}
    />

    <aside
      class="profile-panel"
      class:open={chats.profileOpen}
      aria-hidden={!chats.profileOpen}
      inert={!chats.profileOpen}
      aria-label="Профиль собеседника"
    >
      <div class="profile-head">
        <span class="section-label">Профиль</span>
        <button
          type="button"
          class="panel-close"
          title="Закрыть профиль"
          aria-label="Закрыть профиль собеседника"
          onclick={() => chats.closeProfile()}
        >
          <Icon name="close" size={16} />
        </button>
      </div>

      <div class="profile-body">
        <Avatar initials={chats.active.initials} size={96} src={chats.active.avatarUrl} />
        <h2>{chats.active.name}</h2>
        {#if chats.active.username}
          <p class="profile-handle">@{chats.active.username}</p>
        {:else}
          <p class="profile-handle unset">@ник не задан</p>
        {/if}
        <p class="profile-status">
          <span class="dot" class:online={chats.active.online} aria-hidden="true"></span>
          {formatLastSeen(chats.active.lastSeen, chats.active.online)}
        </p>
      </div>

      <div class="profile-meta">
        <div class="meta-row">
          <span class="meta-label">В Mane Messenger</span>
          <span class="meta-value">с {formatMonthYear(chats.active.memberSince)}</span>
        </div>
        <div class="meta-row">
          <span class="meta-label">Общих чатов</span>
          <span class="meta-value num">{chats.active.sharedChats}</span>
        </div>
      </div>

      <div class="profile-actions">
        <button type="button" class="action primary" onclick={writeMessage}>Написать</button>
        <button type="button" class="action" onclick={archiveConversation}>
          {chats.active.archived ? 'Вернуть из архива' : 'В архив'}
        </button>
        <button type="button" class="action danger" onclick={deleteConversation}>
          Удалить переписку
        </button>
      </div>
    </aside>

    {#if msgMenu}
      <MessageMenu
        x={msgMenu.x}
        y={msgMenu.y}
        messages={msgMenu.messages}
        onreply={replyToMessage}
        oncopy={() => copyMessages(msgMenu?.messages ?? [])}
        onforward={openForward}
        ondelete={askDeleteMessage}
        onselect={startSelection}
      />
    {/if}

    {#if forward}
      <ForwardDialog
        conversations={chats.conversations}
        busy={forwardBusy}
        error={forwardError}
        onpick={(conversationId) => void pickForwardTarget(conversationId)}
        onclose={() => {
          if (!forwardBusy) forward = null;
        }}
      />
    {/if}

    {#if deleteTarget}
      <div class="overlay">
        <div class="dialog" role="dialog" aria-modal="true" aria-labelledby="msg-delete-title">
          <h2 id="msg-delete-title">
            {deleteTarget.scope === 'all' ? 'Удалить у всех?' : 'Удалить у себя?'}
          </h2>
          <p class="dialog-text">
            {#if deleteTarget.scope === 'all'}
              {deleteTarget.messages.length > 1 ? 'Сообщения исчезнут' : 'Сообщение исчезнет'} у вас и у собеседника. Вместо текста останется пометка
              «Сообщение удалено».
            {:else}
              {deleteTarget.messages.length > 1 ? 'Сообщения исчезнут' : 'Сообщение исчезнет'} только из вашего списка. У собеседника {deleteTarget.messages.length > 1 ? 'они останутся' : 'оно останется'}.
            {/if}
          </p>
          {#if deleteError}
            <p class="dialog-error" role="alert">{deleteError}</p>
          {/if}
          <div class="dialog-actions">
            <button
              type="button"
              class="dialog-btn"
              disabled={deleteBusy}
              onclick={cancelDeleteMessage}
            >
              Отмена
            </button>
            <button
              type="button"
              class="dialog-btn danger-solid"
              disabled={deleteBusy}
              onclick={() => void confirmDeleteMessage()}
            >
              Удалить
            </button>
          </div>
        </div>
      </div>
    {/if}
  </section>
{:else}
  <section class="empty">
    {#if chats.conversations.length === 0}
      <h2>Пока нет чатов</h2>
      <p>Добавьте контакт по @нику или коду, чтобы начать переписку.</p>
      <button type="button" class="empty-action" onclick={() => contacts.show()}>
        Добавить контакт
      </button>
    {:else}
      <h2>Выберите диалог</h2>
      <p>Выберите диалог в списке.</p>
    {/if}
  </section>
{/if}

<style>
  .chat {
    position: relative;
    display: flex;
    flex: 1;
    flex-direction: column;
    min-width: 0;
    min-height: 0;
    overflow: hidden;
    background: var(--bg);
  }

  .chat-head {
    display: flex;
    flex: none;
    align-items: center;
    gap: 8px;
    height: var(--header);
    padding: 0 16px;
    border-bottom: 1px solid color-mix(in srgb, var(--border) 80%, transparent);
    background: color-mix(in srgb, var(--surface) 84%, transparent);
    -webkit-backdrop-filter: blur(14px) saturate(1.2);
    backdrop-filter: blur(14px) saturate(1.2);
  }

  .back {
    display: inline-flex;
    flex: none;
    align-items: center;
    justify-content: center;
    width: 32px;
    height: 32px;
    margin-right: 1px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface-2);
    color: var(--muted);
    transition:
      background-color var(--t) var(--ease),
      color var(--t) var(--ease);
  }

  .back:hover {
    color: var(--text);
  }

  .chat-identity {
    display: flex;
    align-items: center;
    gap: 11px;
    min-width: 0;
    color: var(--text);
    text-align: left;
  }

  .who {
    display: flex;
    flex-direction: column;
    gap: 1px;
    min-width: 0;
  }

  .name {
    overflow: hidden;
    font-size: 16px;
    font-weight: 600;
    letter-spacing: -0.01em;
    line-height: 1.2;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .presence {
    display: flex;
    align-items: center;
    gap: 6px;
    overflow: hidden;
    color: var(--muted);
    font-size: 12px;
    font-weight: 400;
    line-height: 1.2;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .presence.typing {
    color: var(--accent);
  }

  .dot {
    flex: none;
    width: 8px;
    height: 8px;
    border-radius: 999px;
    background: var(--muted);
  }

  .dot.online {
    background: var(--success);
  }

  .thread {
    position: relative;
    display: flex;
    flex: 1;
    min-height: 0;
  }

  .messages {
    display: flex;
    flex: 1;
    flex-direction: column;
    gap: 6px;
    min-height: 0;
    padding: 16px;
    overflow-x: hidden;
    overflow-y: auto;
  }

  .load-older {
    flex: none;
    align-self: center;
    padding: 2px 0 6px;
    color: var(--muted);
    font-size: 12px;
  }

  .jump {
    position: absolute;
    right: 16px;
    bottom: 12px;
    display: inline-flex;
    align-items: center;
    gap: 6px;
    height: 30px;
    padding: 0 12px;
    border: 1px solid var(--border);
    border-radius: 999px;
    background: var(--surface-2);
    color: var(--text);
    font-size: 12px;
    font-weight: 600;
    transition: background-color var(--t) var(--ease);
  }

  .jump:hover {
    background: var(--surface);
  }

  .day {
    display: flex;
    flex: none;
    align-items: center;
    gap: 12px;
    margin: 4px 0;
    color: var(--muted);
    font-size: 12px;
    font-weight: 500;
  }

  .day::before,
  .day::after {
    flex: 1;
    height: 1px;
    background: color-mix(in srgb, var(--border) 78%, transparent);
    content: '';
  }

  .day span {
    padding: 2px 8px;
    border-radius: 999px;
    background: color-mix(in srgb, var(--bg) 55%, transparent);
  }

  @supports not ((backdrop-filter: blur(1px)) or (-webkit-backdrop-filter: blur(1px))) {
    .chat-head,
    .profile-panel {
      background: var(--surface);
    }
  }

  @media (max-width: 640px) {
    .messages {
      padding: 12px 10px;
    }

    .chat-head {
      padding: 0 10px;
    }
  }

  .profile-panel {
    position: absolute;
    top: 0;
    right: 0;
    bottom: 0;
    z-index: 30;
    display: flex;
    flex-direction: column;
    width: 320px;
    max-width: 100%;
    padding: 16px 20px 20px;
    border-left: 1px solid var(--border);
    background: color-mix(in srgb, var(--surface) 92%, transparent);
    -webkit-backdrop-filter: blur(16px) saturate(1.15);
    backdrop-filter: blur(16px) saturate(1.15);
    box-shadow: var(--shadow-float);
    overflow-y: auto;
    pointer-events: none;
    transform: translateX(100%);
    transition: transform var(--t) var(--ease);
  }

  .profile-panel.open {
    pointer-events: auto;
    transform: translateX(0);
  }

  .profile-head {
    display: flex;
    flex: none;
    align-items: center;
    justify-content: space-between;
  }

  .panel-close {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 32px;
    height: 32px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface-2);
    color: var(--muted);
    transition: color var(--t) var(--ease);
  }

  .panel-close:hover {
    color: var(--text);
  }

  .profile-body {
    display: flex;
    flex: none;
    flex-direction: column;
    align-items: center;
    gap: 4px;
    padding: 16px 0 0;
    text-align: center;
  }

  .profile-body h2 {
    margin: 8px 0 0;
    font-size: 20px;
    font-weight: 600;
    letter-spacing: -0.01em;
    line-height: 1.3;
  }

  .profile-handle {
    margin: 0;
    color: var(--muted);
    font-family: var(--mono);
    font-size: 13px;
    line-height: 1.3;
  }

  .profile-handle.unset {
    font-family: inherit;
    font-size: 12px;
  }

  .profile-status {
    display: flex;
    align-items: center;
    gap: 6px;
    margin: 0;
    color: var(--muted);
    font-size: 13px;
    line-height: 1.3;
  }

  .profile-meta {
    flex: none;
    margin-top: 20px;
    border-top: 1px solid var(--border);
  }

  .meta-row {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: 16px;
    min-height: 40px;
    padding: 8px 0;
    border-bottom: 1px solid var(--border);
  }

  .meta-label {
    color: var(--muted);
    font-size: 13px;
  }

  .meta-value {
    color: var(--text);
    font-size: 13px;
    text-align: right;
  }

  .profile-actions {
    display: flex;
    flex-direction: column;
    gap: 8px;
    margin-top: auto;
    padding-top: 20px;
  }

  .action {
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

  .action:hover {
    border-color: var(--muted);
  }

  .action.primary {
    border-color: var(--accent);
    background: var(--accent);
    color: var(--accent-text);
  }

  .action.primary:hover {
    border-color: var(--accent);
  }

  .action.danger {
    border-color: color-mix(in srgb, var(--danger) 45%, transparent);
    color: var(--danger);
  }

  .empty {
    display: flex;
    flex: 1;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 4px;
    min-width: 0;
    padding: 16px;
    background: var(--bg);
  }

  .empty h2 {
    margin: 0;
    font-size: 20px;
    font-weight: 600;
    letter-spacing: -0.01em;
    line-height: 1.3;
  }

  .empty p {
    margin: 0;
    color: var(--muted);
    font-size: 13px;
  }

  .empty-action {
    height: 32px;
    margin-top: 8px;
    padding: 0 12px;
    border: 1px solid color-mix(in srgb, var(--accent) 40%, transparent);
    border-radius: var(--radius);
    color: var(--accent);
    font-size: 12px;
    font-weight: 600;
  }

  .empty-action:hover {
    background: color-mix(in srgb, var(--accent) 12%, transparent);
  }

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
    width: 380px;
    max-width: 100%;
    padding: 20px;
    border: 1px solid var(--border);
    border-radius: var(--radius-panel);
    background: var(--surface);
    box-shadow: var(--shadow-float);
  }

  .dialog h2 {
    margin: 0;
    font-size: 16px;
    font-weight: 600;
    letter-spacing: -0.01em;
  }

  .dialog-text {
    margin: 8px 0 0;
    color: var(--muted);
    font-size: 13px;
    line-height: 1.45;
  }

  .dialog-error {
    margin: 8px 0 0;
    color: var(--danger);
    font-size: 12px;
  }

  .dialog-actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    margin-top: 20px;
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
  }

  .dialog-btn:hover {
    border-color: var(--muted);
  }

  .dialog-btn:disabled {
    opacity: 0.5;
    cursor: default;
  }

  .danger-solid {
    border-color: var(--danger);
    background: var(--danger);
    color: var(--bg);
  }

  .danger-solid:hover {
    border-color: var(--danger);
  }

  @media (max-width: 720px) {
    .chat-head {
      gap: 4px;
      height: 52px;
      padding: 0 8px;
    }

    .back {
      width: 34px;
      height: 34px;
    }

    .messages {
      gap: 4px;
      padding: 10px 8px;
    }

    .name {
      font-size: 15px;
    }

    .presence {
      gap: 5px;
      font-size: 11px;
    }

    .day {
      margin: 2px 0;
      font-size: 10.5px;
    }

    .profile-panel {
      width: 100%;
      border-left: 0;
    }

    .overlay {
      padding: 16px;
    }

    .dialog {
      width: 100%;
      max-width: none;
    }

    .dialog-actions {
      flex-wrap: wrap;
    }

    .dialog-btn {
      flex: 1 1 120px;
      height: 44px;
    }

    .action {
      height: 44px;
    }
  }
</style>
