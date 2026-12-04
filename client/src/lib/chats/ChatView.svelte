<script lang="ts">
  import { onDestroy, tick } from 'svelte';
  import Avatar from '../Avatar.svelte';
  import Icon from '../Icon.svelte';
  import { chats } from '../chats.svelte';
  import { contacts } from '../contacts.svelte';
  import { layout } from '../layout.svelte';
  import type { DeleteScope } from '../transport';
  import { dayKey, formatDay, formatLastSeen, formatMonthYear } from '../time';
  import type { Attachment, Message, ObjectKind, ObjectPayload } from '../types';
  import Composer from './Composer.svelte';
  import ForwardDialog from './ForwardDialog.svelte';
  import GroupMembers from './GroupMembers.svelte';
  import MediaViewer from './MediaViewer.svelte';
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
    if (!current) return true;
    const currentFirst = firstMessageOf(current);
    if (currentFirst.own) return true;
    const previous = items[index - 1];
    if (!previous) return true;
    const previousLast =
      previous.kind === 'single'
        ? previous.message
        : previous.messages[previous.messages.length - 1];
    if (previousLast.own) return true;
    // В группе каждый новый автор начинает свою серию.
    return (previousLast.sender?.id ?? '') !== (currentFirst.sender?.id ?? '');
  }

  let scroller = $state<HTMLDivElement | null>(null);
  let focusSignal = $state(0);
  let newCount = $state(0);
  /** M19: сообщение, перед которым стоит разделитель «Новые сообщения». */
  let dividerId = $state<string | null>(null);
  /** Сколько было непрочитано на момент открытия — для fallback-поиска. */
  let dividerUnread = 0;
  /** Разделитель ждёт загрузки сообщений, чтобы встать на место. */
  let dividerPending = false;
  /** Лента прокручена выше, чем на 300px от низа: видна кнопка «Вниз». */
  let awayFromBottom = $state(false);

  let msgMenu = $state<{ messages: Message[]; x: number; y: number } | null>(null);
  let deleteTarget = $state<{ messages: Message[]; scope: DeleteScope } | null>(null);
  let deleteBusy = $state(false);
  let deleteError = $state('');

  let editTarget = $state<Message | null>(null);
  let editText = $state('');
  let editBusy = $state(false);
  let editError = $state('');

  let forward = $state<{ ids: string[] } | null>(null);
  let forwardBusy = $state(false);
  let forwardError = $state('');

  let selectionMode = $state(false);
  let selectedIds = $state<string[]>([]);

  let jumpNotice = $state('');
  let jumpNoticeTimer: number | null = null;

  /** M25: с какого вложения открыт полноэкранный просмотрщик. */
  let mediaViewer = $state<{ messageId: string; attachmentId: string } | null>(null);

  let dropFiles = $state<File[]>([]);
  let dropSignal = $state(0);
  let pinnedBottom = true;

  let lastConversation = '';
  let lastMessageId = '';

  const FOCUSABLE =
    'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';

  /** Focus trap для диалогов: Tab по кругу, Escape закрывает, фокус возвращается. */
  function focusTrap(node: HTMLElement, onClose: () => void) {
    const previous =
      document.activeElement instanceof HTMLElement ? document.activeElement : null;

    function onKeydown(event: KeyboardEvent): void {
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        onClose();
        return;
      }

      if (event.key !== 'Tab') return;

      const items = Array.from(node.querySelectorAll<HTMLElement>(FOCUSABLE)).filter(
        (element) => element.getClientRects().length > 0,
      );
      if (items.length === 0) {
        event.preventDefault();
        return;
      }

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

    node.addEventListener('keydown', onKeydown);
    void tick().then(() => {
      const initial =
        node.querySelector<HTMLElement>('[data-autofocus]') ??
        node.querySelector<HTMLElement>(FOCUSABLE);
      initial?.focus();
    });

    return {
      destroy() {
        node.removeEventListener('keydown', onKeydown);
        if (previous?.isConnected) previous.focus();
        else document.querySelector<HTMLElement>('.composer textarea')?.focus();
      },
    };
  }

  function showJumpNotice(text: string): void {
    jumpNotice = text;
    if (jumpNoticeTimer !== null) window.clearTimeout(jumpNoticeTimer);
    jumpNoticeTimer = window.setTimeout(() => {
      jumpNotice = '';
      jumpNoticeTimer = null;
    }, 2400);
  }

  function isFailed(message: Message): boolean {
    return message.status === 'failed' && message.id.startsWith('pending-');
  }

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

  /** M19: число на кнопке «Вниз» — новые в ленте или непрочитанные беседы. */
  const downBadge = $derived(Math.max(newCount, chats.active?.unread ?? 0));

  const selectedMessages = $derived(
    chats.activeMessages.filter((message) => selectedIds.includes(message.id)),
  );
  const canCopySelection = $derived(copyTextOf(selectedMessages).length > 0);
  /** M28: сервер запретил пересылку хотя бы одного выбранного сообщения. */
  const canForwardSelection = $derived(
    selectedMessages.length > 0 &&
      selectedMessages.every(
        (message) =>
          message.canForward !== false &&
          message.kind !== 'system' &&
          message.status !== 'failed' &&
          !message.id.startsWith('pending-'),
      ),
  );

  /** M20: в direct закрепляет любой участник, в группе — owner/admin. */
  const canPinMessages = $derived(
    chats.active !== null &&
      (chats.active.kind !== 'group' ||
        chats.active.role === 'owner' ||
        chats.active.role === 'admin'),
  );

  function toggleProfile(): void {
    if (chats.profileOpen) chats.closeProfile();
    else chats.openProfile();
  }

  /** Клик по заголовку: direct — профиль, группа — панель участников. */
  function openHeaderPanel(): void {
    if (chats.active?.saved) return;
    if (chats.active?.kind === 'group') {
      if (chats.membersOpen) chats.closeMembers();
      else chats.openMembers();
      return;
    }
    toggleProfile();
  }

  /** M18: «В избранное» — пересылка в self-беседу без выбора получателя. */
  function saveToSaved(ids: string[]): void {
    msgMenu = null;
    void chats.saveToSaved(ids);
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
    // Системные сообщения не пересылаются, не удаляются и не выделяются.
    if (messages.some((message) => message.kind === 'system')) return;
    // Неотправленное сообщение оставляем доступным для «Повторить»/«Удалить».
    const targets = messages.filter(
      (message) => !message.id.startsWith('pending-') || isFailed(message),
    );
    if (targets.length === 0) return;
    msgMenu = { messages: targets, x: point.x, y: point.y };
  }

  function retryFailed(message: Message): void {
    if (!isFailed(message)) return;
    msgMenu = null;
    void chats.retryPending(message.id);
  }

  function discardFailed(message: Message): void {
    if (!isFailed(message)) return;
    chats.discardPending(message.id);
    selectedIds = selectedIds.filter((id) => id !== message.id);
    msgMenu = null;
  }

  function closeMessageMenu(): void {
    msgMenu = null;
  }

  /** M20: диалог редактирования своего текстового сообщения. */
  function openEdit(message: Message): void {
    msgMenu = null;
    editTarget = message;
    editText = message.text;
    editError = '';
  }

  function cancelEdit(): void {
    if (editBusy) return;
    editTarget = null;
    editError = '';
  }

  async function saveEdit(): Promise<void> {
    if (!editTarget || editBusy) return;
    if (!editText.trim()) {
      editError = 'Введите текст сообщения.';
      return;
    }
    editBusy = true;
    editError = '';
    try {
      await chats.editMessage(editTarget.id, editText);
      editTarget = null;
    } catch {
      editError = 'Не удалось сохранить изменения.';
    } finally {
      editBusy = false;
    }
  }

  /** M20: подпись закреплённого сообщения в баннере. */
  function pinnedText(message: Message): string {
    if (message.deleted) return 'Сообщение удалено';
    if (message.attachments && message.attachments.length > 0) {
      return message.text || 'Вложение';
    }
    if (message.kind && message.kind !== 'text' && message.kind !== 'system') {
      return message.excerpt || 'Вложение';
    }
    return message.text || message.excerpt || 'Сообщение';
  }

  function pinnedAuthor(message: Message): string {
    return message.own ? 'Вы' : (message.sender?.displayName || chats.active?.name || '');
  }

  /** M20: «Закрепить»/«Открепить» из меню сообщения. */
  async function togglePin(message: Message): Promise<void> {
    const conversation = chats.active;
    if (!conversation) return;
    msgMenu = null;
    const pinned = conversation.pinnedMessageId === message.id;
    try {
      await chats.pinMessage(conversation.id, pinned ? null : message.id);
    } catch {
      showJumpNotice(pinned ? 'Не удалось открепить сообщение' : 'Не удалось закрепить сообщение');
    }
  }

  function unpinPinned(): void {
    const pinned = chats.active?.pinnedMessage;
    if (pinned) void togglePin(pinned);
  }

  function jumpToPinned(): void {
    const pinned = chats.active?.pinnedMessage;
    if (pinned) void jumpTo(pinned.id);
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

  /** true — сообщение действительно ушло; при сбое композер оставляет черновик. */
  async function sendMessage(
    text: string,
    attachments: Attachment[],
    object?: { kind: ObjectKind; payload: ObjectPayload },
  ): Promise<boolean> {
    const conversation = chats.active;
    if (!conversation) return false;

    const failedBefore = new Set(
      conversation.messages
        .filter((message) => message.status === 'failed')
        .map((message) => message.id),
    );

    await chats.send(text, attachments, object);

    return !conversation.messages.some(
      (message) => message.status === 'failed' && !failedBefore.has(message.id),
    );
  }

  function openForward(ids: string[]): void {
    if (ids.length === 0) return;
    forwardError = '';
    forward = { ids };
    msgMenu = null;
  }

  function startSelection(messages: Message[]): void {
    const selectable = messages.filter((message) => message.kind !== 'system');
    if (selectable.length === 0) return;
    selectionMode = true;
    selectedIds = [...new Set(selectable.map((message) => message.id))];
    msgMenu = null;
  }

  function toggleSelected(messages: Message[]): void {
    const ids = messages
      .filter((message) => message.kind !== 'system')
      .map((message) => message.id);
    if (ids.length === 0) return;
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
    if (!canForwardSelection) return;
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

    // Неотправленное удаляется локально: на сервере его нет.
    if (messages.every(isFailed)) {
      for (const message of messages) chats.discardPending(message.id);
      selectedIds = selectedIds.filter(
        (id) => !messages.some((message) => message.id === id),
      );
      msgMenu = null;
      return;
    }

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
      const messages = deleteTarget.messages;
      const ids = messages.map((message) => message.id);
      for (const message of messages) {
        if (isFailed(message)) chats.discardPending(message.id);
        else await chats.deleteMessage(message.id, deleteTarget.scope);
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

  async function jumpTo(id: string): Promise<void> {
    const start = scroller;
    if (!start || !id) return;

    let target = start.querySelector<HTMLElement>(
      `[data-message-id="${cssEscape(id)}"]`,
    );

    if (!target) {
      const conversationId = chats.activeId;
      if (!conversationId) {
        showJumpNotice('Сообщение не найдено');
        return;
      }

      const found = await chats.ensureLoadedUntil(conversationId, id);
      await tick();

      if (chats.activeId !== conversationId) return;
      target = scroller?.querySelector<HTMLElement>(
        `[data-message-id="${cssEscape(id)}"]`,
      ) ?? null;

      if (!found || !target) {
        showJumpNotice('Не удалось найти сообщение');
        return;
      }
    }

    target.scrollIntoView({ block: 'center', behavior: 'smooth' });
    chats.flashMessage(id);
  }

  function nearBottom(): boolean {
    const el = scroller;
    if (!el) return true;
    return el.scrollHeight - el.scrollTop - el.clientHeight < 80;
  }

  /** Fallback без `first_unread_id` (старый сервер): первые непрочитанные
   *  сообщения среди загруженной страницы. */
  function firstUnreadFallback(): string | null {
    const conversation = chats.active;
    if (!conversation) return null;
    const incoming = conversation.messages.filter(
      (message) => !message.own && message.kind !== 'system' && message.deleted !== true,
    );
    if (incoming.length === 0) return null;
    const index = Math.max(0, incoming.length - Math.max(1, dividerUnread));
    return incoming[index]?.id ?? null;
  }

  function hasDividerMessage(): boolean {
    return Boolean(dividerId) &&
      chats.activeMessages.some((message) => message.id === dividerId);
  }

  /** Прокрутить ленту к первому непрочитанному, а не в самый низ. */
  async function scrollToDivider(): Promise<void> {
    await tick();
    const el = scroller;
    if (!el || !dividerId || chats.highlightId) return;
    const target = el.querySelector<HTMLElement>(
      `[data-message-id="${cssEscape(dividerId)}"]`,
    );
    if (!target) return;
    const top =
      target.getBoundingClientRect().top -
      el.getBoundingClientRect().top +
      el.scrollTop -
      56;
    el.scrollTo({ top: Math.max(0, top), behavior: 'auto' });
    pinnedBottom = false;
    chats.atBottom = false;
    awayFromBottom = true;
  }

  function scrollToBottom(smooth = false): void {
    newCount = 0;
    dividerId = null;
    dividerPending = false;
    pinnedBottom = true;
    awayFromBottom = false;
    chats.atBottom = true;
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

    const gap = el.scrollHeight - el.scrollTop - el.clientHeight;
    pinnedBottom = gap < 80;
    awayFromBottom = gap > 300;
    chats.atBottom = pinnedBottom;

    if (pinnedBottom) {
      newCount = 0;
      // Разделитель живёт до первого прокручивания вниз.
      dividerId = null;
      dividerPending = false;
      const active = chats.active;
      if (active && active.unread > 0) void chats.markRead(active.id);
    }

    const conversation = chats.active;
    if (!conversation) return;
    if (!conversation.hasMore && conversation.prefetched.length === 0) return;
    if (conversation.loadingOlder) return;
    if (el.scrollTop >= 80) return;

    const conversationId = conversation.id;
    const prevHeight = el.scrollHeight;
    const prevTop = el.scrollTop;
    const added = await chats.loadOlder();
    if (!added) return;

    await tick();

    // Пока грузилась история, пользователь мог открыть другой чат.
    if (chats.activeId !== conversationId || scroller !== el) return;
    el.scrollTop = el.scrollHeight - prevHeight + prevTop;
  }

  function onWindowClick(event: MouseEvent): void {
    const target = event.target;
    const element = target instanceof Element ? target : null;

    if (msgMenu) {
      if (!element?.closest('[data-message-menu]')) closeMessageMenu();
    }

    if (chats.profileOpen) {
      if (!element?.closest('.chat-identity, .profile-panel')) chats.closeProfile();
    }

    if (chats.membersOpen) {
      if (!element?.closest('.chat-identity, .group-panel')) chats.closeMembers();
    }
  }

  /** M25: просмотрщик сам обрабатывает Esc и стрелки. */
  function openMedia(message: Message, attachment: Attachment): void {
    mediaViewer = { messageId: message.id, attachmentId: attachment.id };
  }

  // Смена беседы закрывает просмотрщик: его список относится к прошлой ленте.
  $effect(() => {
    void chats.activeId;
    mediaViewer = null;
  });

  function onWindowKeydown(event: KeyboardEvent): void {
    if (event.key !== 'Escape') return;
    if (mediaViewer) return;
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
    if (chats.membersOpen) {
      chats.closeMembers();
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

  // Переход из поиска: когда сообщение догружено и отрисовано — к нему.
  $effect(() => {
    const id = chats.highlightId;
    void chats.highlightSeq;

    if (!id) return;

    void tick().then(() => {
      const el = scroller;
      if (!el || chats.highlightId !== id) return;
      const target = el.querySelector<HTMLElement>(
        `[data-message-id="${cssEscape(id)}"]`,
      );
      target?.scrollIntoView({ block: 'center', behavior: 'smooth' });
    });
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
      jumpNotice = '';
      chats.clearReply();
      exitSelection();

      // M19: снимок до mark_read; DTO даёт точный первый непрочитанный,
      // загруженная страница — fallback для старого сервера.
      const snapshot = chats.consumeOpeningUnread();
      const initialFirst = snapshot.firstId ?? conversation.firstUnreadId;
      const initialUnread = Math.max(snapshot.unread, conversation.unread);
      dividerUnread = initialUnread;
      dividerId = initialFirst;
      dividerPending = Boolean(initialFirst) || initialUnread > 0;

      if (dividerPending) {
        pinnedBottom = false;
        awayFromBottom = true;
        chats.atBottom = false;
        void scrollToDivider();
      } else {
        pinnedBottom = true;
        awayFromBottom = false;
        chats.atBottom = true;
        scrollToBottom();
      }

      void chats.open(conversation.id).then(() => {
        if (chats.activeId !== conversation.id || !dividerPending) return;
        if (dividerUnread > 0 && !hasDividerMessage()) {
          dividerId = firstUnreadFallback();
        }
        dividerPending = false;
        if (dividerId) void scrollToDivider();
      });
      return;
    }

    if (id && id !== lastMessageId) {
      lastMessageId = id;

      if (dividerPending) {
        if (dividerUnread > 0 && !hasDividerMessage()) {
          dividerId = firstUnreadFallback();
        }
        dividerPending = false;
        if (dividerId) {
          pinnedBottom = false;
          chats.atBottom = false;
          awayFromBottom = true;
          void scrollToDivider();
          return;
        }
      }

      if (last.own || nearBottom()) {
        pinnedBottom = true;
        scrollToBottom();
      } else {
        newCount += 1;
      }
    }
  });

  /** Картинка догрузилась и увеличила ленту: не уводим пользователя вверх. */
  $effect(() => {
    const el = scroller;
    if (!el) return;

    const onLoad = (event: Event): void => {
      if (!(event.target instanceof HTMLImageElement)) return;
      if (pinnedBottom) scrollToBottom();
    };

    el.addEventListener('load', onLoad, true);
    return () => el.removeEventListener('load', onLoad, true);
  });

  function onChatDragOver(event: DragEvent): void {
    if (!event.dataTransfer?.types.includes('Files')) return;
    event.preventDefault();
    event.dataTransfer.dropEffect = 'copy';
  }

  function onChatDrop(event: DragEvent): void {
    if (event.defaultPrevented) return;
    const files = Array.from(event.dataTransfer?.files ?? []);
    if (files.length === 0) return;
    event.preventDefault();
    dropFiles = files;
    dropSignal += 1;
    focusSignal += 1;
  }

  onDestroy(() => {
    chats.closeProfile();
    if (jumpNoticeTimer !== null) window.clearTimeout(jumpNoticeTimer);
  });
</script>

<svelte:window onclick={onWindowClick} onkeydown={onWindowKeydown} />

{#if chats.active}
  <section
    class="chat"
    aria-label="Диалог с {chats.active.name}"
    ondragover={onChatDragOver}
    ondrop={onChatDrop}
  >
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
        title={chats.active.saved
          ? 'Избранное'
          : chats.active.kind === 'group'
            ? 'Участники группы'
            : 'Профиль собеседника'}
        aria-label={chats.active.saved
          ? 'Избранное'
          : chats.active.kind === 'group'
            ? 'Открыть участников группы: ' + chats.active.name
            : 'Открыть профиль: ' + chats.active.name}
        aria-expanded={chats.active.saved
          ? false
          : chats.active.kind === 'group'
            ? chats.membersOpen
            : chats.profileOpen}
        onclick={openHeaderPanel}
      >
        {#if chats.active.saved}
          <span class="avatar-saved" aria-hidden="true">
            <Icon name="bookmark" size={layout.isMobile ? 14 : 16} />
          </span>
        {:else}
          <Avatar
            initials={chats.active.initials}
            size={layout.isMobile ? 24 : 28}
            src={chats.active.avatarUrl}
          />
        {/if}
        <span class="who">
          <span class="name">{chats.active.name}</span>
          <span class="presence" class:typing={chats.active.typing}>
            {#if chats.active.saved}
              Личные заметки
            {:else if chats.active.kind === 'group'}
              {chats.active.membersCount}
              {chats.active.membersCount === 1 ? 'участник' : 'участников'}
            {:else}
              <span class="dot" class:online={chats.active.online} aria-hidden="true"></span>
              {#if chats.active.typing}
                печатает…
              {:else if chats.active.peerDeleted}
                удалён
              {:else}
                {formatLastSeen(chats.active.lastSeen, chats.active.online)}
              {/if}
            {/if}
          </span>
        </span>
      </button>
    </header>

    {#if selectionMode}
      <SelectionBar
        count={selectedMessages.length}
        canCopy={canCopySelection}
        canForward={canForwardSelection}
        onforward={forwardSelection}
        oncopy={copySelection}
        oncancel={exitSelection}
      />
    {/if}

    <div class="thread">
      {#if chats.active.pinnedMessage}
        <div class="pinned-banner">
          <button
            type="button"
            class="pinned-open"
            title="Перейти к закреплённому сообщению"
            onclick={jumpToPinned}
          >
            <span class="pinned-icon" aria-hidden="true">
              <Icon name="pin" size={15} />
            </span>
            <span class="pinned-body">
              <span class="pinned-author">{pinnedAuthor(chats.active.pinnedMessage)}</span>
              <span class="pinned-text">{pinnedText(chats.active.pinnedMessage)}</span>
            </span>
          </button>
          {#if canPinMessages}
            <button
              type="button"
              class="pinned-remove"
              title="Открепить"
              aria-label="Открепить сообщение"
              onclick={unpinPinned}
            >
              <Icon name="close" size={14} />
            </button>
          {/if}
        </div>
      {/if}
      <div
        class="messages scroll-area"
        bind:this={scroller}
        role="log"
        aria-live="polite"
        aria-relevant="additions"
        aria-label="Сообщения"
        onscroll={() => void onScroll()}
      >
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
            {#if dividerId && firstMessageOf(item).id === dividerId}
              <div class="unread-divider" role="separator" aria-label="Новые сообщения">
                <span>Новые сообщения</span>
              </div>
            {/if}
            {#if item.kind === 'single'}
              <MessageBubble
                message={item.message}
                peerName={item.message.sender?.displayName || chats.active.name}
                peerAvatar={chats.active.kind === 'group'
                  ? (item.message.sender?.avatarUrl ?? null)
                  : chats.active.avatarUrl}
                peerInitials={chats.active.kind === 'group' ? '' : chats.active.initials}
                firstInGroup={startsPeerSeries(group.items, index)}
                selectionMode={selectionMode}
                selected={selectedIds.includes(item.message.id)}
                highlight={chats.highlightId === item.message.id}
                onmenu={openMessageMenu}
                onselect={toggleSelected}
                onjump={jumpTo}
                onretry={retryFailed}
                ondiscard={discardFailed}
                onmediaopen={openMedia}
              />
            {:else}
              <MessageBubble
                message={item.messages[0]}
                batch={item.messages}
                peerName={item.messages[0].sender?.displayName || chats.active.name}
                peerAvatar={chats.active.kind === 'group'
                  ? (item.messages[0].sender?.avatarUrl ?? null)
                  : chats.active.avatarUrl}
                peerInitials={chats.active.kind === 'group' ? '' : chats.active.initials}
                firstInGroup={startsPeerSeries(group.items, index)}
                selectionMode={selectionMode}
                selected={item.messages.every((message) => selectedIds.includes(message.id))}
                highlight={item.messages.some((message) => message.id === chats.highlightId)}
                onmenu={openMessageMenu}
                onselect={toggleSelected}
                onjump={jumpTo}
                onretry={retryFailed}
                ondiscard={discardFailed}
                onmediaopen={openMedia}
              />
            {/if}
          {/each}
        {/each}
      </div>

      {#if awayFromBottom}
        <button
          type="button"
          class="down"
          aria-label={downBadge > 0
            ? `Вниз, непрочитанных: ${downBadge}`
            : 'Вниз к последним сообщениям'}
          title="Вниз"
          onclick={() => scrollToBottom(true)}
        >
          <Icon name="down" size={18} />
          {#if downBadge > 0}
            <span class="down-badge" aria-hidden="true">{downBadge > 99 ? '99+' : downBadge}</span>
          {/if}
        </button>
      {/if}

      {#if jumpNotice}
        <p class="jump-notice" role="status">{jumpNotice}</p>
      {/if}
    </div>

    <Composer
      conversationId={chats.active.id}
      onSend={sendMessage}
      onTyping={() => chats.notifyTyping()}
      reply={chats.reply}
      onCancelReply={() => chats.clearReply()}
      {focusSignal}
      {dropFiles}
      {dropSignal}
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
        <button
          type="button"
          class="action"
          aria-pressed={chats.active.muted}
          onclick={() => chats.active && chats.toggleMute(chats.active.id)}
        >
          {chats.active.muted ? 'Включить звук' : 'Без звука'}
        </button>
        <button type="button" class="action" onclick={archiveConversation}>
          {chats.active.archived ? 'Вернуть из архива' : 'В архив'}
        </button>
        <button type="button" class="action danger" onclick={deleteConversation}>
          Удалить переписку
        </button>
      </div>
    </aside>

    {#if chats.active.kind === 'group' && chats.membersOpen}
      <GroupMembers conversation={chats.active} />
    {/if}

    {#if msgMenu}
      <MessageMenu
        x={msgMenu.x}
        y={msgMenu.y}
        messages={msgMenu.messages}
        onclose={closeMessageMenu}
        onretry={retryFailed}
        ondiscard={discardFailed}
        onreply={replyToMessage}
        oncopy={() => copyMessages(msgMenu?.messages ?? [])}
        onforward={openForward}
        onsave={saveToSaved}
        ondelete={askDeleteMessage}
        onselect={startSelection}
        onedit={openEdit}
        onpin={(message) => void togglePin(message)}
        canPin={canPinMessages}
        pinnedId={chats.active.pinnedMessageId}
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
        <div
          class="dialog"
          role="dialog"
          aria-modal="true"
          aria-labelledby="msg-delete-title"
          use:focusTrap={cancelDeleteMessage}
        >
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
              data-autofocus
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

    {#if editTarget}
      <div class="overlay">
        <div
          class="dialog"
          role="dialog"
          aria-modal="true"
          aria-labelledby="msg-edit-title"
          use:focusTrap={cancelEdit}
        >
          <h2 id="msg-edit-title">Изменить сообщение</h2>
          <textarea
            class="edit-input"
            bind:value={editText}
            rows={4}
            maxlength={4096}
            data-autofocus
            onkeydown={(event) => {
              if (event.key === 'Enter' && (event.ctrlKey || event.metaKey)) {
                event.preventDefault();
                void saveEdit();
              }
            }}
          ></textarea>
          {#if editError}
            <p class="dialog-error" role="alert">{editError}</p>
          {/if}
          <div class="dialog-actions">
            <button
              type="button"
              class="dialog-btn"
              disabled={editBusy}
              onclick={cancelEdit}
            >
              Отмена
            </button>
            <button
              type="button"
              class="dialog-btn primary-solid"
              disabled={editBusy || !editText.trim()}
              onclick={() => void saveEdit()}
            >
              Сохранить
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

{#if mediaViewer && chats.active}
  <MediaViewer
    messages={chats.activeMessages}
    startMessageId={mediaViewer.messageId}
    startAttachmentId={mediaViewer.attachmentId}
    hasolder={chats.active.hasMore}
    onclose={() => (mediaViewer = null)}
    onrequestolder={() => chats.loadOlder()}
  />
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

  .avatar-saved {
    display: inline-flex;
    flex: none;
    align-items: center;
    justify-content: center;
    width: 28px;
    height: 28px;
    border: 1px solid color-mix(in srgb, var(--accent) 45%, var(--border));
    border-radius: 50%;
    background: color-mix(in srgb, var(--accent) 12%, var(--surface));
    color: var(--accent);
  }

  @media (max-width: 720px) {
    .avatar-saved {
      width: 24px;
      height: 24px;
    }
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
    flex-direction: column;
    min-height: 0;
  }

  .pinned-banner {
    display: flex;
    flex: none;
    align-items: stretch;
    border-bottom: 1px solid var(--border);
    background: color-mix(in srgb, var(--accent) 6%, var(--surface));
  }

  .pinned-open {
    display: flex;
    flex: 1;
    align-items: center;
    gap: 8px;
    min-width: 0;
    padding: 8px 12px;
    border: 0;
    background: transparent;
    color: inherit;
    text-align: left;
  }

  .pinned-open:hover {
    background: color-mix(in srgb, var(--accent) 9%, transparent);
  }

  .pinned-icon {
    display: flex;
    flex: none;
    color: var(--accent);
  }

  .pinned-body {
    display: flex;
    flex-direction: column;
    gap: 1px;
    min-width: 0;
  }

  .pinned-author {
    color: var(--accent);
    font-size: 11px;
    font-weight: 600;
    line-height: 1.2;
  }

  .pinned-text {
    overflow: hidden;
    color: var(--text);
    font-size: 12.5px;
    line-height: 1.3;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .pinned-remove {
    display: flex;
    flex: none;
    align-items: center;
    justify-content: center;
    width: 36px;
    border: 0;
    background: transparent;
    color: var(--muted);
  }

  .pinned-remove:hover {
    color: var(--text);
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

  .unread-divider {
    display: flex;
    flex: none;
    align-items: center;
    gap: 10px;
    margin: 8px 2px 4px;
    color: var(--accent);
    font-size: 12px;
    font-weight: 600;
    line-height: 1.2;
  }

  .unread-divider::before,
  .unread-divider::after {
    content: "";
    flex: 1;
    height: 1px;
    background: color-mix(in srgb, var(--accent) 40%, var(--border));
  }

  .unread-divider span {
    flex: none;
  }

  .down {
    position: absolute;
    right: 16px;
    bottom: 12px;
    z-index: 5;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 40px;
    height: 40px;
    border: 1px solid var(--border);
    border-radius: 50%;
    background: var(--surface-2);
    color: var(--text);
    box-shadow: var(--shadow-float);
    transition:
      background-color var(--t) var(--ease),
      transform var(--t) var(--ease);
  }

  .down:hover {
    background: var(--surface);
  }

  .down:active {
    transform: translateY(1px);
  }

  .down-badge {
    position: absolute;
    top: -6px;
    right: -6px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    min-width: 18px;
    height: 18px;
    padding: 0 5px;
    border-radius: 999px;
    background: var(--accent);
    color: var(--accent-text);
    font-size: 10px;
    font-weight: 700;
    line-height: 1;
  }

  .jump-notice {
    position: absolute;
    left: 50%;
    bottom: 12px;
    margin: 0;
    padding: 7px 12px;
    border: 1px solid var(--border);
    border-radius: 10px;
    background: var(--surface-2);
    color: var(--muted);
    font-size: 12px;
    transform: translateX(-50%);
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

  .edit-input {
    width: 100%;
    min-height: 96px;
    margin-top: 12px;
    padding: 10px 12px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface-2);
    color: var(--text);
    font: inherit;
    font-size: 13.5px;
    line-height: 1.45;
    resize: vertical;
  }

  .edit-input:focus {
    border-color: var(--accent);
    outline: none;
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

  .primary-solid {
    border-color: var(--accent);
    background: var(--accent);
    color: var(--accent-text);
  }

  .primary-solid:hover {
    border-color: var(--accent);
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

    .unread-divider {
      margin: 6px 2px 2px;
      font-size: 11px;
    }

    .down {
      right: 12px;
      bottom: 10px;
      width: 38px;
      height: 38px;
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
