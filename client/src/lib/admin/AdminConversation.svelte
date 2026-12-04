<script lang="ts">
  import { onMount } from 'svelte';
  import { attachmentOf, formatSize, originalUrl, thumbnailUrl } from '../chats/attachments';
  import { toAppError } from '../ipc';
  import { transport } from '../transport';
  import type { ConversationDto, MessageDto } from '../api-types';
  import type { Attachment } from '../types';
  import { formatDateTime, shortId } from './format';
  import type { AdminUser } from './types';

  let {
    user,
    onclose,
  }: { user: AdminUser; onclose: () => void } = $props();

  const PAGE = 50;

  let conversations = $state<ConversationDto[]>([]);
  let listLoading = $state(true);
  let listError = $state('');

  let selectedId = $state<string | null>(null);
  let messages = $state<MessageDto[]>([]);
  let hasMore = $state(false);
  let messagesLoading = $state(false);
  let olderLoading = $state(false);
  let messagesError = $state('');
  let requestId = 0;

  let attUrls = $state<
    Record<string, { thumb?: string | null; src?: string | null }>
  >({});

  const selected = $derived(
    conversations.find((conversation) => conversation.id === selectedId) ?? null,
  );

  function peerName(conversation: ConversationDto): string {
    if (!conversation.peer) {
      return conversation.title || 'Группа';
    }
    return (
      conversation.peer.display_name ||
      conversation.peer.email ||
      shortId(conversation.peer.id)
    );
  }

  function authorName(message: MessageDto): string {
    if (message.sender_id === user.id) return user.display_name || user.email;
    if (message.sender) {
      return message.sender.display_name || shortId(message.sender.id);
    }
    if (selected) return peerName(selected);
    return shortId(message.sender_id);
  }

  function messageText(message: MessageDto): string {
    return message.body ?? 'Текст недоступен';
  }

  async function loadConversations(): Promise<void> {
    listLoading = true;
    listError = '';

    try {
      conversations = await transport.adminUserConversations(user.id);
      if (conversations.length > 0) {
        await selectConversation(conversations[0].id);
      }
    } catch (caught) {
      listError = toAppError(caught).message || 'Не удалось загрузить беседы';
    } finally {
      listLoading = false;
    }
  }

  async function resolveAttachments(items: MessageDto[]): Promise<void> {
    const next: Record<string, { thumb?: string | null; src?: string | null }> = {};

    await Promise.all(
      items.map(async (message) => {
        const attachment = attachmentOf(message);
        if (!attachment || attachment.expired) return;

        if (attachment.kind === 'image') {
          next[attachment.id] = {
            thumb: await thumbnailUrl(attachment.sha).catch(() => null),
          };
        } else if (attachment.kind === 'video') {
          next[attachment.id] = {
            src: await originalUrl(attachment.sha).catch(() => null),
          };
        }
      }),
    );

    attUrls = { ...attUrls, ...next };
  }

  async function openAttachment(attachment: Attachment): Promise<void> {
    await transport.attachmentOpen(attachment.sha);
  }

  async function selectConversation(id: string): Promise<void> {
    if (selectedId === id && messages.length > 0) return;

    const ticket = ++requestId;
    selectedId = id;
    messages = [];
    hasMore = false;
    messagesError = '';
    messagesLoading = true;

    try {
      const page = await transport.adminConversationMessages(id, undefined, PAGE);
      if (ticket !== requestId) return;
      messages = page.items;
      hasMore = page.has_more;
      await resolveAttachments(page.items);
    } catch (caught) {
      if (ticket !== requestId) return;
      messagesError = toAppError(caught).message || 'Не удалось загрузить переписку';
    } finally {
      if (ticket === requestId) messagesLoading = false;
    }
  }

  async function loadOlder(): Promise<void> {
    const first = messages[0];
    if (!selectedId || !first || olderLoading) return;

    const ticket = requestId;
    olderLoading = true;

    try {
      const page = await transport.adminConversationMessages(selectedId, first.id, PAGE);
      if (ticket !== requestId) return;
      messages = [...page.items, ...messages];
      hasMore = page.has_more;
      await resolveAttachments(page.items);
    } catch (caught) {
      if (ticket !== requestId) return;
      messagesError = toAppError(caught).message || 'Не удалось загрузить переписку';
    } finally {
      olderLoading = false;
    }
  }

  function onKeydown(event: KeyboardEvent): void {
    if (event.key === 'Escape') onclose();
  }

  onMount(() => void loadConversations());
</script>

<svelte:window onkeydown={onKeydown} />

<div class="overlay">
  <div class="panel" role="dialog" aria-modal="true" aria-label="Переписка пользователя">
    <header class="head">
      <div class="head-text">
        <h2>Переписка</h2>
        <p>{user.display_name || user.email} · только чтение</p>
      </div>
      <button type="button" class="admin-btn-ghost" onclick={onclose}>Закрыть</button>
    </header>

    <div class="body">
      <aside class="convs">
        {#if listLoading}
          <p class="hint">Загрузка…</p>
        {:else if listError}
          <p class="error" role="alert">{listError}</p>
        {:else if conversations.length === 0}
          <p class="hint">Бесед нет.</p>
        {:else}
          {#each conversations as conversation (conversation.id)}
            <button
              type="button"
              class="conv"
              class:active={conversation.id === selectedId}
              onclick={() => void selectConversation(conversation.id)}
            >
              <span class="conv-name">{peerName(conversation)}</span>
              <span class="conv-time num">{formatDateTime(conversation.updated_at)}</span>
            </button>
          {/each}
        {/if}
      </aside>

      <div class="history scroll-area">
        {#if messagesError}
          <p class="error" role="alert">{messagesError}</p>
        {/if}

        {#if hasMore && !messagesLoading}
          <button
            type="button"
            class="admin-btn-ghost older"
            disabled={olderLoading}
            onclick={() => void loadOlder()}
          >
            {olderLoading ? 'Загрузка…' : 'Показать ещё'}
          </button>
        {/if}

        {#if messagesLoading}
          <p class="hint">Загрузка…</p>
        {:else if messages.length === 0}
          <p class="hint">Сообщений нет.</p>
        {:else}
          {#each messages as message (message.id)}
            {@const attachment = attachmentOf(message)}
            <article class="msg" class:deleted={message.deleted}>
              <div class="msg-head">
                <span class="author">{authorName(message)}</span>
                <span class="time num">{formatDateTime(message.sent_at)}</span>
                {#if message.deleted}
                  <span class="admin-badge danger">удалено</span>
                {/if}
              </div>
              {#if message.body !== null || message.deleted}
                <p class="text">{messageText(message)}</p>
              {/if}
              {#if attachment}
                {#if attachment.expired}
                  <p class="att-expired">Файл удалён с сервера · {attachment.name}</p>
                {:else if attachment.kind === 'image'}
                  <button
                    type="button"
                    class="att-image"
                    title={attachment.name}
                    onclick={() => void openAttachment(attachment)}
                  >
                    {#if attUrls[attachment.id]?.thumb}
                      <img src={attUrls[attachment.id].thumb} alt={attachment.name} />
                    {:else}
                      <span class="att-image-fallback">{attachment.name}</span>
                    {/if}
                  </button>
                  <p class="att-meta">{attachment.name} · {formatSize(attachment.size)}</p>
                {:else if attachment.kind === 'video'}
                  {#if attUrls[attachment.id]?.src}
                    <!-- svelte-ignore a11y_media_has_caption -->
                    <video
                      class="att-video"
                      controls
                      preload="metadata"
                      src={attUrls[attachment.id].src}
                    ></video>
                  {/if}
                  <p class="att-meta">{attachment.name} · {formatSize(attachment.size)}</p>
                {:else}
                  <p class="att-file">{attachment.name} · {formatSize(attachment.size)}</p>
                {/if}
              {/if}
            </article>
          {/each}
        {/if}
      </div>
    </div>
  </div>
</div>

<style>
  .overlay {
    position: fixed;
    inset: 0;
    z-index: 300;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 24px;
    background: color-mix(in srgb, var(--bg) 72%, transparent);
  }

  .panel {
    display: flex;
    flex-direction: column;
    width: 760px;
    max-width: 100%;
    height: 560px;
    max-height: 100%;
    overflow: hidden;
    border: 1px solid var(--border);
    border-radius: var(--radius-card);
    background: var(--surface);
  }

  .head {
    display: flex;
    flex: none;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
    padding: 16px;
    border-bottom: 1px solid var(--border);
  }

  .head-text {
    min-width: 0;
  }

  .head h2 {
    margin: 0;
    font-size: 16px;
    font-weight: 600;
    letter-spacing: -0.01em;
  }

  .head p {
    margin: 2px 0 0;
    overflow: hidden;
    color: var(--muted);
    font-size: 12px;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .body {
    display: flex;
    flex: 1;
    min-height: 0;
  }

  .convs {
    display: flex;
    flex: none;
    flex-direction: column;
    width: 220px;
    overflow-y: auto;
    border-right: 1px solid var(--border);
  }

  .conv {
    display: flex;
    flex-direction: column;
    gap: 2px;
    padding: 10px 12px;
    border-bottom: 1px solid var(--border);
    color: var(--text);
    font: inherit;
    text-align: left;
  }

  .conv:hover {
    background: var(--surface-2);
  }

  .conv.active {
    background: var(--surface-2);
    box-shadow: inset 2px 0 0 var(--accent);
  }

  .conv-name {
    overflow: hidden;
    font-size: 13px;
    font-weight: 500;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .conv-time {
    color: var(--muted);
    font-size: 11px;
  }

  .history {
    display: flex;
    flex: 1;
    flex-direction: column;
    gap: 10px;
    min-width: 0;
    padding: 16px;
    overflow-y: auto;
  }

  .older {
    align-self: center;
  }

  .msg {
    padding: 8px 12px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface-2);
  }

  .msg.deleted {
    border-style: dashed;
  }

  .msg-head {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
  }

  .author {
    font-size: 12px;
    font-weight: 600;
  }

  .time {
    color: var(--muted);
    font-size: 11px;
  }

  .text {
    margin: 4px 0 0;
    overflow-wrap: anywhere;
    font-size: 13px;
    line-height: 1.45;
    white-space: pre-wrap;
  }

  .msg.deleted .text {
    color: var(--muted);
    font-style: italic;
  }

  .att-image {
    display: block;
    max-width: 260px;
    margin-top: 6px;
    padding: 0;
    overflow: hidden;
    border: 1px solid var(--border);
    border-radius: 8px;
    background: var(--surface);
    cursor: pointer;
  }

  .att-image img {
    display: block;
    width: 100%;
    max-height: 220px;
    object-fit: cover;
  }

  .att-image-fallback {
    display: block;
    padding: 12px;
    color: var(--muted);
    font-size: 12px;
  }

  .att-video {
    display: block;
    width: 100%;
    max-width: 320px;
    margin-top: 6px;
    border-radius: 8px;
    background: var(--bg);
  }

  .att-meta,
  .att-file {
    margin: 4px 0 0;
    color: var(--muted);
    font-size: 12px;
    overflow-wrap: anywhere;
  }

  .att-expired {
    margin: 6px 0 0;
    padding: 6px 10px;
    border: 1px dashed var(--border);
    border-radius: 8px;
    color: var(--muted);
    font-size: 12px;
  }

  .hint {
    margin: 0;
    padding: 12px;
    color: var(--muted);
    font-size: 12px;
  }

  .error {
    margin: 0;
    padding: 12px;
    color: var(--danger);
    font-size: 12px;
  }
</style>
