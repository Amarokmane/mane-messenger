<script lang="ts">
  import { onDestroy } from 'svelte';
  import Avatar from '../Avatar.svelte';
  import MessageStatus from './MessageStatus.svelte';
  import AttachmentView from './AttachmentView.svelte';
  import AttachmentAlbum from './AttachmentAlbum.svelte';
  import LinkPreview from './LinkPreview.svelte';
  import MessageObject from './MessageObject.svelte';
  import StickerView from './StickerView.svelte';
  import VoiceMessage from './VoiceMessage.svelte';
  import { albumOf } from './attachments';
  import { firstLink, linkify } from './linkify';
  import { authorNameOf, forwardedFromOf, replyOf, replyText } from './message-meta';
  import { hasTauriBridge } from '../ipc';
  import { transport } from '../transport';
  import { formatTime } from '../time';
  import type { Attachment, Message } from '../types';

  /** Объекты M9 рисуются карточкой; их сырой JSON в тексте показывать нельзя. */
  const CARD_KINDS = new Set<string>(['event', 'geo', 'poll', 'contact']);

  function isCard(kind: string | undefined): boolean {
    return kind !== undefined && CARD_KINDS.has(kind);
  }

  let {
    message,
    batch = [],
    peerName = '',
    peerAvatar = null,
    peerInitials = '',
    firstInGroup = true,
    selectionMode = false,
    selected = false,
    highlight = false,
    onmenu,
    onselect,
    onjump,
    onretry,
    ondiscard,
    onmediaopen,
  }: {
    message: Message;
    batch?: Message[];
    peerName?: string;
    /** Аватар собеседника для входящих сообщений. */
    peerAvatar?: string | null;
    /** Инициалы собеседника, если аватара нет. */
    peerInitials?: string;
    /** Первое сообщение серии: у остальных аватар скрыт. */
    firstInGroup?: boolean;
    selectionMode?: boolean;
    selected?: boolean;
    highlight?: boolean;
    onmenu?: (messages: Message[], point: { x: number; y: number }) => void;
    onselect?: (messages: Message[]) => void;
    onjump?: (id: string) => void;
    onretry?: (message: Message) => void;
    ondiscard?: (message: Message) => void;
    /** M25: открыть просмотрщик на вложении этого сообщения. */
    onmediaopen?: (message: Message, attachment: Attachment) => void;
  } = $props();

  const items = $derived(batch.length > 0 ? batch : [message]);
  const primary = $derived(items[0]);
  const own = $derived(primary.own);
  const multi = $derived(items.length > 1);
  const quote = $derived(multi ? null : replyOf(primary));
  const forwarded = $derived(forwardedFromOf(primary));
  /** Превью только для первой ссылки основного текста: не в цитате и не в пересылке. */
  const previewUrl = $derived(
    !multi && !primary.deleted && primary.text ? firstLink(primary.text) : null,
  );
  const albumCount = $derived(
    items.reduce((total, item) => total + albumOf(item).length, 0),
  );
  const last = $derived(items[items.length - 1]);
  const hasMedia = $derived(albumCount > 0);
  const sticker = $derived(
    !multi && primary.kind === 'sticker' ? primary.sticker ?? null : null,
  );
  const failed = $derived(!multi && primary.status === 'failed');
  const showPeerName = $derived(!own && (hasMedia || firstInGroup));
  const initials = $derived.by(() => {
    if (peerInitials) return peerInitials;
    return peerName
      .trim()
      .split(/\s+/)
      .slice(0, 2)
      .map((part) => part[0] ?? '')
      .join('')
      .toUpperCase();
  });

  let pressTimer: number | null = null;
  let suppressClick = false;
  let suppressTimer: number | null = null;
  let origin = { x: 0, y: 0 };

  function cancelPress(): void {
    if (pressTimer !== null) {
      window.clearTimeout(pressTimer);
      pressTimer = null;
    }
  }

  /** Долгое нажатие не должно превращаться в клик, который закроет меню. */
  function suppressNextClick(): void {
    suppressClick = true;
    if (suppressTimer !== null) window.clearTimeout(suppressTimer);
    suppressTimer = window.setTimeout(() => {
      suppressClick = false;
      suppressTimer = null;
    }, 500);
  }

  function openMenu(x: number, y: number): void {
    cancelPress();
    suppressNextClick();
    if (onmenu) onmenu(items, { x, y });
  }

  function onpointerdown(event: PointerEvent): void {
    if (event.pointerType === 'mouse' || selectionMode || !onmenu) return;

    origin = { x: event.clientX, y: event.clientY };
    cancelPress();
    pressTimer = window.setTimeout(() => {
      pressTimer = null;
      openMenu(origin.x, origin.y);
    }, 500);
  }

  function onpointermove(event: PointerEvent): void {
    if (pressTimer === null) return;
    const dx = event.clientX - origin.x;
    const dy = event.clientY - origin.y;
    if (Math.hypot(dx, dy) > 10) cancelPress();
  }

  function onpointerup(): void {
    cancelPress();
  }

  function oncontextmenu(event: MouseEvent): void {
    if (!onmenu) return;
    event.preventDefault();
    cancelPress();
    openMenu(event.clientX, event.clientY);
  }

  function toggle(event?: MouseEvent): void {
    if (suppressClick) {
      suppressClick = false;
      event?.preventDefault();
      event?.stopPropagation();
      return;
    }
    if (!selectionMode) return;
    onselect?.(items);
  }

  function onkeydown(event: KeyboardEvent): void {
    if (!selectionMode) return;
    if (event.key !== 'Enter' && event.key !== ' ') return;
    event.preventDefault();
    toggle();
  }

  function toggleCheckbox(event: MouseEvent): void {
    event.stopPropagation();
    onselect?.(items);
  }

  /** В режиме выделения клик по медиа выбирает сообщение, а не открывает его. */
  function openMedia(message: Message, attachment: Attachment): void {
    if (selectionMode) return;
    onmediaopen?.(message, attachment);
  }

  function jump(): void {
    if (!quote) return;
    onjump?.(quote.id);
  }

  function openExternal(url: string): void {
    if (hasTauriBridge()) {
      void transport.openUrl(url);
      return;
    }
    window.open(url, '_blank', 'noopener,noreferrer');
  }

  /** Клик по `<a>`: в вебе работает штатный target, в Tauri — системный браузер. */
  function onLinkClick(event: MouseEvent, url: string): void {
    event.stopPropagation();

    if (selectionMode) {
      event.preventDefault();
      onselect?.(items);
      return;
    }

    if (hasTauriBridge()) {
      event.preventDefault();
      void transport.openUrl(url);
    }
  }

  /** Клик по карточке: она — кнопка, поэтому браузер открываем сами. */
  function onPreviewOpen(url: string): void {
    if (selectionMode) {
      onselect?.(items);
      return;
    }
    openExternal(url);
  }

  onDestroy(() => {
    cancelPress();
    if (suppressTimer !== null) window.clearTimeout(suppressTimer);
  });
</script>

<!-- svelte-ignore a11y_no_noninteractive_tabindex -->
{#if primary.kind === 'system'}
  <div class="system-row" role="note">{primary.text}</div>
{:else}
<div
  class="row"
  class:own
  class:highlight
  class:selected
  class:selectable={selectionMode}
  role={selectionMode ? 'button' : 'article'}
  tabindex={selectionMode ? 0 : undefined}
  onkeydown={onkeydown}
  onpointerdown={onpointerdown}
  onpointermove={onpointermove}
  onpointerup={onpointerup}
  onpointercancel={onpointerup}
  oncontextmenu={oncontextmenu}
  onclick={toggle}
>
  {#each items as item (item.id)}
    <span class="anchor" data-message-id={item.id} aria-hidden="true"></span>
  {/each}

  {#if selectionMode}
    <button
      type="button"
      class="checkbox"
      class:on={selected}
      aria-pressed={selected}
      aria-label={selected ? 'Снять выделение' : 'Выделить сообщение'}
      onclick={toggleCheckbox}
    >
      {#if selected}
        <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="3" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="M20 6 9 17l-5-5" />
        </svg>
      {/if}
    </button>
  {/if}

  {#if !own}
    <span class="peer-avatar" class:ghost={!firstInGroup}>
      <Avatar initials={initials} size={26} src={peerAvatar} />
    </span>
  {/if}

  <div
    class="stack"
    class:media={albumCount === 1}
    class:album={albumCount > 1}
    class:batch={multi}
  >
    {#if showPeerName}
      <span class="peer-name">{peerName}</span>
    {/if}

    <div
      class="bubble"
      class:own
      class:failed={!multi && primary.status === 'failed'}
      class:deleted={!multi && primary.deleted}
      class:album-2={albumCount === 2}
      class:album-3={albumCount > 2}
      class:batch-bubble={multi}
      class:sticker={sticker !== null}
    >
    {#if multi}
      <div class="forward-head">
        <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="m15 17 5-5-5-5" />
          <path d="M20 12H9a4 4 0 0 0-4 4v1" />
        </svg>
        <span>Переслано{forwarded ? ` от ${forwarded.displayName}` : ''}</span>
      </div>
      <div class="batch">
        {#each items as item (item.id)}
          {@const album = albumOf(item)}
          <div class="batch-item">
            <span class="batch-author">{authorNameOf(item, 'Вы', peerName)}</span>
            {#if item.deleted}
              <p class="text deleted-text">Сообщение удалено</p>
            {:else}
              {#if item.kind === 'sticker' && item.sticker}
                <StickerView
                  sticker={item.sticker}
                  attachment={album[0] ?? null}
                  compact
                  onopen={(attachment) => openMedia(item, attachment)}
                />
              {:else if album.length === 1}
                <div class="attachment" class:voice={album[0].kind === 'audio'}>
                  {#if album[0].kind === 'audio'}
                    <VoiceMessage attachment={album[0]} compact />
                  {:else}
                    <AttachmentView
                      attachment={album[0]}
                      onopen={(attachment) => openMedia(item, attachment)}
                    />
                  {/if}
                </div>
              {:else if album.length > 1}
                <div class="attachment">
                  <AttachmentAlbum
                    attachments={album}
                    onopen={(attachment) => openMedia(item, attachment)}
                  />
                </div>
              {/if}
              {#if isCard(item.kind)}
                <MessageObject message={item} />
              {:else if item.kind === 'other'}
                <p class="text unsupported">Неподдерживаемое сообщение</p>
              {/if}
              {#if item.text && item.kind !== 'other' && !isCard(item.kind)}
                <p class="text">
                  {#each linkify(item.text) as segment, index (index)}{#if segment.kind === 'link'}<a class="link" href={segment.url} target="_blank" rel="noopener noreferrer" onclick={(event) => onLinkClick(event, segment.url)}>{segment.text}</a>{:else if segment.kind === 'mention'}<span class="mention">{segment.text}</span>{:else}{segment.text}{/if}{/each}
                </p>
              {/if}
            {/if}
          </div>
        {/each}
      </div>
    {:else}
      {#if forwarded}
        <div class="forward-head">
          <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="m15 17 5-5-5-5" />
            <path d="M20 12H9a4 4 0 0 0-4 4v1" />
          </svg>
          <span>Переслано от {forwarded.displayName}</span>
        </div>
      {/if}

      {#if quote}
        <button
          type="button"
          class="quote"
          title="Перейти к сообщению"
          onclick={(event) => {
            event.stopPropagation();
            jump();
          }}
        >
          <span class="quote-mark" aria-hidden="true"></span>
          <span class="quote-body">
            <span class="quote-name">{quote.senderName}</span>
            <span class="quote-text" class:deleted-quote={quote.deleted}>
              {replyText(quote)}
            </span>
          </span>
        </button>
      {/if}

      {#if primary.deleted}
        <p class="text deleted-text">Сообщение удалено</p>
      {:else}
        {#if sticker}
          <StickerView
            sticker={sticker}
            attachment={primary.attachment ?? albumOf(primary)[0] ?? null}
            onopen={(attachment) => openMedia(primary, attachment)}
          />
        {:else if albumCount === 1}
          {@const only = albumOf(primary)[0]}
          <div class="attachment" class:voice={only.kind === 'audio'}>
            {#if only.kind === 'audio'}
              <VoiceMessage attachment={only} compact={forwarded !== null} />
            {:else}
              <AttachmentView
                attachment={only}
                onopen={(attachment) => openMedia(primary, attachment)}
              />
            {/if}
          </div>
        {:else if albumCount > 1}
          <div class="attachment">
            <AttachmentAlbum
              attachments={albumOf(primary)}
              onopen={(attachment) => openMedia(primary, attachment)}
            />
          </div>
        {/if}
        {#if isCard(primary.kind)}
          <MessageObject message={primary} />
        {:else if primary.kind === 'other'}
          <p class="text unsupported">Неподдерживаемое сообщение</p>
        {/if}
        {#if primary.text && primary.kind !== 'other' && !isCard(primary.kind)}
          <p class="text">
            {#each linkify(primary.text) as segment, index (index)}{#if segment.kind === 'link'}<a class="link" href={segment.url} target="_blank" rel="noopener noreferrer" onclick={(event) => onLinkClick(event, segment.url)}>{segment.text}</a>{:else if segment.kind === 'mention'}<span class="mention">{segment.text}</span>{:else}{segment.text}{/if}{/each}
          </p>
        {/if}
        {#if previewUrl}
          <LinkPreview url={previewUrl} onopen={onPreviewOpen} />
        {/if}
      {/if}
    {/if}

    <div class="meta">
      {#if primary.editedAt && !primary.deleted}
        <span class="edited">изменено</span>
      {/if}
      <span class="time num">{formatTime(last.sentAt)}</span>
      {#if own && !multi && primary.status && !primary.deleted}
        <MessageStatus status={primary.status} reason={primary.failReason ?? null} />
      {/if}
    </div>

    {#if failed && (onretry || ondiscard)}
      <div class="failed-actions">
        {#if onretry}
          <button
            type="button"
            class="failed-btn"
            onclick={(event) => {
              event.stopPropagation();
              onretry(primary);
            }}
          >
            Повторить
          </button>
        {/if}
        {#if ondiscard}
          <button
            type="button"
            class="failed-btn danger"
            onclick={(event) => {
              event.stopPropagation();
              ondiscard(primary);
            }}
          >
            Удалить
          </button>
        {/if}
      </div>
    {/if}
    </div>
  </div>

  {#if onmenu}
    <button
      type="button"
      class="more"
      title="Действия с сообщением"
      aria-label="Действия с сообщением"
      aria-haspopup="menu"
      onclick={(event) => {
        event.stopPropagation();
        const rect = event.currentTarget.getBoundingClientRect();
        openMenu(rect.right, rect.bottom);
      }}
    >
      <span aria-hidden="true">⋯</span>
    </button>
  {/if}
</div>
{/if}

<style>
  .system-row {
    align-self: center;
    max-width: 80%;
    padding: 2px 12px;
    color: var(--muted);
    font-size: 12px;
    line-height: 1.45;
    text-align: center;
    overflow-wrap: anywhere;
  }

  .row {
    position: relative;
    display: flex;
    flex: none;
    align-items: flex-end;
    gap: 6px;
    justify-content: flex-start;
    width: 100%;
    -webkit-touch-callout: none;
  }

  .row.own {
    justify-content: flex-end;
  }

  .row.selectable {
    cursor: pointer;
  }

  @media (hover: none) {
    .row {
      user-select: none;
    }
  }

  .anchor {
    position: absolute;
    top: 0;
    width: 0;
    height: 0;
    pointer-events: none;
  }

  .checkbox {
    display: inline-flex;
    flex: none;
    align-self: center;
    align-items: center;
    justify-content: center;
    width: 20px;
    height: 20px;
    border: 1px solid var(--border);
    border-radius: 6px;
    background: var(--surface);
    color: var(--accent-text);
  }

  .peer-avatar {
    display: inline-flex;
    flex: none;
    align-self: flex-end;
    margin-bottom: 2px;
  }

  /* Место под аватар сохраняется, чтобы пузыри серии не «прыгали». */
  .peer-avatar.ghost {
    visibility: hidden;
  }

  .stack {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 2px;
    min-width: 0;
    max-width: max(240px, 68%);
  }

  .stack.media {
    max-width: min(420px, 100%);
  }

  .stack.album,
  .stack.batch {
    max-width: min(500px, 100%);
  }

  .peer-name {
    max-width: 100%;
    overflow: hidden;
    padding: 0 2px;
    color: var(--muted);
    font-size: 11.5px;
    font-weight: 600;
    line-height: 1.25;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .checkbox.on {
    border-color: var(--accent);
    background: var(--accent);
  }

  .bubble {
    display: flex;
    flex-direction: column;
    max-width: 100%;
    padding: 9px 13px;
    border: 1px solid color-mix(in srgb, var(--border) 85%, var(--surface));
    border-radius: var(--bubble-radius);
    background: var(--surface-2);
    color: var(--text);
    transition:
      background-color var(--t) var(--ease),
      border-color var(--t) var(--ease),
      box-shadow var(--t) var(--ease);
  }

  /* Свой пузырь: тон акцента поверх непрозрачной панели. */
  .bubble.own {
    border-color: color-mix(in srgb, var(--accent) 24%, var(--surface));
    background:
      linear-gradient(
        160deg,
        color-mix(in srgb, var(--accent) 17%, var(--surface)),
        color-mix(in srgb, var(--accent) 9%, var(--surface))
      );
  }

  .bubble.failed {
    border-color: color-mix(in srgb, var(--danger) 45%, transparent);
  }

  /* M24: стикер без пузыря — только картинка и компактная мета. */
  .bubble.sticker {
    width: max-content;
    padding: 0;
    border: 0;
    background: none;
    box-shadow: none;
  }

  .bubble.sticker .meta {
    align-self: flex-end;
    margin-top: 2px;
    padding: 2px 8px;
    border-radius: 999px;
    background: color-mix(in srgb, var(--surface) 82%, transparent);
  }

  .failed-actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    margin-top: 6px;
  }

  .failed-btn {
    padding: 2px 0;
    border: none;
    background: none;
    color: color-mix(in srgb, var(--accent) 82%, var(--text));
    font-size: 12px;
    font-weight: 600;
  }

  .failed-btn.danger {
    color: var(--danger);
  }

  .failed-btn:hover {
    text-decoration: underline;
  }

  .bubble.deleted {
    background: var(--surface-2);
  }

  /* Мягкая подсветка только там, где есть курсор. */
  @media (hover: hover) {
    .row:hover .bubble {
      border-color: color-mix(in srgb, var(--accent) 22%, var(--border));
    }

    .row.own:hover .bubble {
      border-color: color-mix(in srgb, var(--accent) 38%, var(--surface));
    }
  }

  /* Подряд идущие сообщения одного автора: внутренние углы меньше. */
  :global(.row.own) + :global(.row.own) .bubble {
    border-top-right-radius: var(--bubble-radius-inner);
  }

  :global(.row.own:has(+ .row.own)) .bubble {
    border-bottom-right-radius: var(--bubble-radius-inner);
  }

  :global(.row:not(.own)) + :global(.row:not(.own)) .bubble {
    border-top-left-radius: var(--bubble-radius-inner);
  }

  :global(.row:not(.own):has(+ .row:not(.own))) .bubble {
    border-bottom-left-radius: var(--bubble-radius-inner);
  }

  .row.selected .bubble {
    border-color: color-mix(in srgb, var(--accent) 55%, transparent);
  }

  .row.highlight .bubble {
    border-color: var(--accent);
    box-shadow: 0 0 0 2px color-mix(in srgb, var(--accent) 30%, transparent);
    transition: box-shadow 160ms var(--ease), border-color 160ms var(--ease);
  }

  .text {
    margin: 0;
    overflow-wrap: anywhere;
    font-size: 14px;
    line-height: 1.45;
    white-space: pre-wrap;
  }

  .link {
    color: color-mix(in srgb, var(--accent) 78%, var(--text));
    text-decoration: none;
    text-underline-offset: 2px;
    transition: color var(--t) var(--ease);
  }

  .link:hover {
    text-decoration: underline;
  }

  .link:focus-visible {
    outline: 2px solid color-mix(in srgb, var(--accent) 65%, transparent);
    outline-offset: 1px;
    border-radius: 3px;
  }

  .mention {
    color: color-mix(in srgb, var(--accent) 82%, var(--text));
    font-weight: 500;
  }

  .attachment {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .attachment + .text {
    margin-top: 4px;
  }

  .deleted-text,
  .unsupported {
    color: var(--muted);
    font-style: italic;
  }

  .forward-head {
    position: relative;
    display: flex;
    align-items: center;
    gap: 5px;
    margin-bottom: 6px;
    padding-left: 8px;
    color: color-mix(in srgb, var(--text) 74%, var(--surface));
    font-size: 11.5px;
    font-weight: 500;
    line-height: 1.25;
  }

  .forward-head::before {
    position: absolute;
    top: 1px;
    bottom: 1px;
    left: 0;
    width: 2px;
    border-radius: 2px;
    background: color-mix(in srgb, var(--accent) 62%, transparent);
    content: '';
  }

  .forward-head svg {
    flex: none;
    opacity: 0.9;
  }

  .quote {
    display: flex;
    gap: 7px;
    align-items: stretch;
    width: 100%;
    margin: 0 0 6px;
    padding: 5px 8px 5px 0;
    border: 0;
    border-radius: 8px;
    background: color-mix(in srgb, var(--text) 5%, transparent);
    text-align: left;
    transition: background-color var(--t) var(--ease);
  }

  @media (hover: hover) {
    .quote:hover {
      background: color-mix(in srgb, var(--text) 8%, transparent);
    }
  }

  .quote-mark {
    flex: none;
    width: 2px;
    margin: 1px 0;
    border-radius: 2px;
    background: var(--accent);
  }

  .quote-body {
    display: flex;
    flex-direction: column;
    gap: 1px;
    min-width: 0;
  }

  .quote-name {
    overflow: hidden;
    color: color-mix(in srgb, var(--accent) 74%, var(--text));
    font-size: 11.5px;
    font-weight: 600;
    line-height: 1.3;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .quote-text {
    display: -webkit-box;
    overflow: hidden;
    color: color-mix(in srgb, var(--text) 74%, var(--surface));
    font-size: 11.5px;
    line-height: 1.35;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    overflow-wrap: anywhere;
  }

  .quote-text.deleted-quote {
    font-style: italic;
  }

  .quote:hover .quote-text {
    color: var(--text);
  }

  .batch {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .batch-item {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .batch-item + .batch-item {
    padding-top: 8px;
    border-top: 1px solid color-mix(in srgb, var(--border) 70%, transparent);
  }

  .batch-author {
    color: color-mix(in srgb, var(--accent) 74%, var(--text));
    font-size: 12px;
    font-weight: 600;
    line-height: 1.3;
  }

  .meta {
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: 5px;
    margin-top: 3px;
  }

  .time {
    color: color-mix(in srgb, var(--text) 74%, var(--surface));
    font-size: 10.5px;
    font-weight: 500;
    line-height: 1;
    letter-spacing: 0.01em;
  }

  .edited {
    color: color-mix(in srgb, var(--text) 58%, var(--surface));
    font-size: 10.5px;
    font-style: italic;
    line-height: 1;
  }

  .row.own .time {
    color: color-mix(in srgb, var(--text) 76%, var(--surface));
  }

  @media (max-width: 640px) {
    .row {
      gap: 5px;
    }

    .stack {
      max-width: 82%;
    }

    .stack.media {
      max-width: 78%;
    }

    .stack.album,
    .stack.batch {
      max-width: 86%;
    }

    .bubble {
      max-width: 100%;
      padding: 8px 11px;
    }

    .peer-name {
      font-size: 11px;
      line-height: 1.2;
    }

    .text {
      font-size: 13.5px;
      line-height: 1.42;
    }

    .time {
      font-size: 10px;
    }
  }

  .more {
    flex: none;
    width: 24px;
    height: 24px;
    border-radius: 6px;
    color: var(--muted);
    font-size: 16px;
    line-height: 1;
    opacity: 0;
    transition: background-color var(--t) var(--ease), opacity var(--t) var(--ease);
  }

  .row:hover .more,
  .more:focus-visible {
    opacity: 1;
  }

  .more:hover {
    background: var(--surface-2);
    color: var(--text);
  }
</style>
