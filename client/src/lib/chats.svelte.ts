import type {
  ConnectionState,
  ConversationDto,
  GroupMemberDto,
  MessageDto,
  StreamEvent,
} from './api-types';
import { auth } from './auth.svelte';
import {
  albumOf,
  attachmentsLabel,
  attachmentsOf,
  sendWithAttachments,
} from './chats/attachments';
import type { ReplyView } from './chats/message-meta';
import { connection } from './connection.svelte';
import { eventReminders } from './event-reminders';
import { toAppError } from './ipc';
import { layout } from './layout.svelte';
import { focusState } from './focus.svelte';
import { notifications } from './notifications.svelte';
import { route } from './route.svelte';
import { transport, type DeleteScope } from './transport';
import type {
  AppErrorBody,
  Attachment,
  AttendanceState,
  AttendanceStatus,
  Conversation,
  GroupMember,
  Message,
  MessageKind,
  MessageStatus,
  ObjectKind,
  ObjectPayload,
  PollState,
  Sticker,
  StickerRef,
  User,
  UserFolder,
} from './types';

const STORAGE_KEY = 'mm.chats-state';
const PAGE_SIZE = 50;
/** Сколько страниц истории тянуть фоном за одно открытие беседы. */
const PREFETCH_PAGES = 20;
const TYPING_MS = 3000;
/** Не чаще одного `typing` в 2 с на беседу. */
const TYPING_THROTTLE_MS = 2000;
/** Один POST `/read` на беседу за это окно, отправляется максимальный id. */
const READ_DEBOUNCE_MS = 500;
const DELETED_PREVIEW = 'Сообщение удалено';
const CROCKFORD = '0123456789ABCDEFGHJKMNPQRSTVWXYZ';

/** ULID для `client_id`: тот же формат, что у сервера и браузерного транспорта. */
function newClientId(): string {
  let time = Date.now();
  let stamp = '';

  for (let index = 0; index < 10; index += 1) {
    stamp = CROCKFORD[time % 32] + stamp;
    time = Math.floor(time / 32);
  }

  const bytes = new Uint8Array(16);
  crypto.getRandomValues(bytes);

  let random = '';
  for (let index = 0; index < 16; index += 1) {
    random += CROCKFORD[bytes[index] % 32];
  }

  return stamp + random;
}

interface StoredChatMeta {
  folderId: string | null;
  archived: boolean;
}

interface StoredState {
  folders: UserFolder[];
  conversations: Record<string, StoredChatMeta>;
}

const STATUS_RANK: Record<MessageStatus, number> = {
  sending: 0,
  sent: 1,
  delivered: 2,
  read: 3,
  failed: 4,
};

const typingTimers = new Map<string, number>();

function initialsOf(name: string): string {
  return name
    .split(/\s+/)
    .filter(Boolean)
    .slice(0, 2)
    .map((part) => Array.from(part)[0]?.toUpperCase() ?? '')
    .join('');
}

function isPending(message: Message): boolean {
  return message.id.startsWith('pending-');
}

/** Окно и вкладка видимы и в фокусе: уведомлять не нужно. */
function isWindowFocused(): boolean {
  return focusState.active;
}

function statusOf(message: MessageDto): MessageStatus {
  if (message.failed_at != null || message.status === 'failed') return 'failed';
  if (message.read_at != null || message.status === 'read') return 'read';
  if (message.delivered_at != null || message.status === 'delivered') return 'delivered';
  return 'sent';
}

/** Метка времени из DTO; кривые/отсутствующие значения не дают «Invalid Date». */
function timestampOf(message: MessageDto): number {
  const raw =
    (message as MessageDto & { sentAt?: unknown }).sent_at ??
    (message as unknown as { sentAt?: unknown }).sentAt;
  const value = typeof raw === 'number' ? raw : Number(raw);
  return Number.isFinite(value) && value > 0 ? value : Date.now();
}

function kindOfMessage(kind: string | undefined): MessageKind {
  switch (kind) {
    case 'system':
      return 'system';
    case 'event':
    case 'geo':
    case 'poll':
    case 'contact':
    case 'image':
    case 'video':
    case 'audio':
    case 'file':
    case 'sticker':
      return kind;
    case 'text':
    case undefined:
    case '':
      return 'text';
    default:
      return 'other';
  }
}

/** Payload приходит как произвольный JSON: показываем только объектам M9. */
function objectPayloadOf(
  kind: MessageKind,
  payload: unknown,
): ObjectPayload | null {
  if (kind !== 'event' && kind !== 'geo' && kind !== 'poll' && kind !== 'contact') {
    return null;
  }
  if (!payload || typeof payload !== 'object') return null;
  return payload as ObjectPayload;
}

/** M24: `payload.sticker` приходит в snake_case; null у остальных типов. */
function stickerRefOf(payload: unknown): StickerRef | null {
  if (!payload || typeof payload !== 'object' || !('sticker' in payload)) return null;
  const raw = (payload as { sticker?: unknown }).sticker;
  if (!raw || typeof raw !== 'object') return null;
  const value = raw as {
    id?: unknown;
    blob_sha?: unknown;
    url?: unknown;
    width?: unknown;
    height?: unknown;
  };
  if (typeof value.id !== 'string' || typeof value.blob_sha !== 'string') return null;
  const width = typeof value.width === 'number' ? value.width : null;
  const height = typeof value.height === 'number' ? value.height : null;
  return {
    id: value.id,
    blobSha: value.blob_sha,
    url: typeof value.url === 'string' ? value.url : '',
    width,
    height,
  };
}

function toMessage(message: MessageDto, myId: string): Message {
  const deleted = message.deleted === true || message.deleted_at != null;
  const attachments = deleted ? [] : attachmentsOf(message);
  const kind = kindOfMessage(message.kind);

  return {
    id: message.id,
    text: deleted ? '' : (message.body ?? ''),
    sentAt: timestampOf(message),
    editedAt: message.edited_at ?? null,
    own: message.sender_id === myId,
    kind,
    payload: deleted ? null : objectPayloadOf(kind, message.payload),
    sticker: deleted ? null : stickerRefOf(message.payload),
    poll: deleted ? null : (message.poll ?? null),
    attendance: deleted ? null : (message.attendance ?? null),
    excerpt: message.excerpt,
    sender: message.sender
      ? {
          id: message.sender.id,
          displayName: message.sender.display_name,
          username: message.sender.username ?? null,
          avatarUrl: message.sender.avatar_url ?? null,
          online: message.sender.online === true,
          lastSeen: message.sender.last_seen ?? null,
        }
      : null,
    status: statusOf(message),
    failReason: message.fail_reason,
    deleted,
    attachment: attachments[0] ?? null,
    attachments,
    replyTo: message.reply_to
      ? {
          id: message.reply_to.id,
          senderId: message.reply_to.sender_id,
          senderName: message.reply_to.sender_name,
          kind: message.reply_to.kind,
          excerpt: message.reply_to.excerpt,
          hasAttachment: message.reply_to.has_attachment,
          deleted: message.reply_to.deleted,
        }
      : null,
    forwardedFrom: message.forwarded_from
      ? {
          id: message.forwarded_from.id,
          displayName: message.forwarded_from.display_name,
          username: message.forwarded_from.username ?? null,
          avatarUrl: message.forwarded_from.avatar_url ?? null,
        }
      : null,
    forwardBatchId: message.forward_batch_id ?? null,
    canForward: message.can_forward ?? true,
    mentions: Array.isArray(message.mentions) ? message.mentions : [],
  } as Message;
}

/** Подпись без текста: одно вложение — «Фото»/«Видео»/«Файл». */
function attachmentPreview(attachments: Attachment[]): string {
  if (attachments.length === 0) return '';
  if (attachments.length === 1) {
    const attachment = attachments[0];
    if (attachment.expired) return 'Файл больше не хранится';
    if (attachment.kind === 'image') return 'Фото';
    if (attachment.kind === 'video') return 'Видео';
    if (attachment.kind === 'audio') return 'Голосовое сообщение';
    return 'Файл';
  }
  return attachmentsLabel(attachments);
}

function previewOf(message: MessageDto, group = false, myId = ''): string {
  if (message.deleted === true || message.deleted_at != null) return DELETED_PREVIEW;

  // Неизвестный тип не должен показывать сырой JSON в списке и уведомлении.
  if (
    message.kind &&
    !['text', 'system', 'image', 'video', 'file', 'event', 'geo', 'poll', 'contact', 'sticker'].includes(
      message.kind,
    )
  ) {
    return 'Неподдерживаемое сообщение';
  }

  // Сервер уже отдаёт готовую выдержку для объектов: «Событие: …» и т.п.
  const body = (message.body ?? '').trim() ? (message.body as string) : (message.excerpt ?? '');
  let text = body || attachmentPreview(attachmentsOf(message));
  if (!text && message.kind === 'sticker') text = 'Стикер';
  if (
    !text &&
    (message.kind === 'event' ||
      message.kind === 'geo' ||
      message.kind === 'poll' ||
      message.kind === 'contact')
  ) {
    text = objectPreview(
      message.kind as ObjectKind,
      message.payload as ObjectPayload | null | undefined,
    );
  }
  if (!text) text = 'Сообщение';

  if (!group || message.kind === 'system') return text;
  if (message.sender_id === myId) return `Вы: ${text}`;

  const author = message.sender?.display_name?.trim();
  return author ? `${author}: ${text}` : text;
}

/** Выдержка объекта для превью, пока сервер не пришёл (pending). */
export function objectPreview(
  kind: ObjectKind,
  payload: ObjectPayload | null | undefined,
): string {
  if (!payload) return 'Неподдерживаемое сообщение';
  switch (kind) {
    case 'event':
      return `Событие: ${'title' in payload ? payload.title : ''}`;
    case 'geo': {
      if (!('lat' in payload)) return 'Геоточка';
      const label = payload.label?.trim();
      return `Геоточка: ${label || `${payload.lat}, ${payload.lon}`}`;
    }
    case 'poll':
      return `Опрос: ${'question' in payload ? payload.question : ''}`;
    case 'contact':
      return 'Контакт';
    default:
      return 'Неподдерживаемое сообщение';
  }
}

function messagePreview(message: Message, group = false): string {
  if (message.deleted) return DELETED_PREVIEW;
  if (message.kind === 'other') return 'Неподдерживаемое сообщение';
  if (message.kind === 'event' || message.kind === 'geo' || message.kind === 'poll' || message.kind === 'contact') {
    return message.excerpt || objectPreview(message.kind, message.payload) || 'Объект';
  }
  const text = message.text || (message.excerpt ?? '');
  if (text) return text;
  return attachmentPreview(message.attachments ?? []);
}

/** Превью для конкретной беседы: в группе добавляется автор. */
function previewFor(conversation: Conversation, message: Message): string {
  return messagePreview(message, conversation.kind === 'group');
}

/** Ответ транспорта может быть DTO (snake_case) или уже готовым `Message`. */
function toSent(raw: MessageDto | Message, myId: string): Message {
  if ('text' in raw && !('sent_at' in raw)) return raw as Message;
  return toMessage(raw as MessageDto, myId);
}

function sortMessages(messages: Message[]): Message[] {  const real = messages.filter((message) => !isPending(message));
  const pending = messages.filter(isPending);
  real.sort((a, b) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0));
  pending.sort((a, b) => a.sentAt - b.sentAt);
  return [...real, ...pending];
}

/**
 * Слить пришедшую страницу с уже показанными сообщениями по id.
 * Существующие записи главнее: `message.new`, локальный статус и удаление
 * не должны откатываться к более старому снимку страницы.
 */
function mergeMessages(existing: Message[], incoming: Message[]): Message[] {
  const byId = new Map<string, Message>();

  for (const message of incoming) byId.set(message.id, message);

  for (const message of existing) {
    const previous = byId.get(message.id);
    if (!previous) {
      byId.set(message.id, message);
      continue;
    }

    // Существующая запись главнее по тексту/локальному состоянию, но статус
    // не откатываем, а удаление и очистку вложений применяем из любого источника.
    const merged: Message = { ...previous, ...message };
    // M20: более свежая правка (в т.ч. с другого устройства) заменяет текст.
    if ((message.editedAt ?? 0) > (previous.editedAt ?? 0)) {
      merged.text = message.text;
      merged.editedAt = message.editedAt;
      merged.excerpt = message.excerpt;
    }
    const previousRank = STATUS_RANK[previous.status ?? 'sent'];
    const incomingRank = STATUS_RANK[merged.status ?? 'sent'];
    if (previousRank > incomingRank) merged.status = previous.status;

    if (previous.deleted || message.deleted) {
      merged.deleted = true;
      merged.text = '';
      merged.attachments = [];
      merged.attachment = null;
    }

    byId.set(message.id, merged);
  }

  return sortMessages([...byId.values()]);
}

/** M18: self-беседа. Сервер отдаёт `saved`, но direct с `peer.id == me.id`
 *  тоже считаем «Избранным» — на случай старого сервера/кэша. */
function isSavedDto(dto: ConversationDto, myId: string): boolean {
  return (
    dto.saved === true ||
    (dto.kind === 'direct' && myId.length > 0 && dto.peer?.id === myId)
  );
}

function toConversation(dto: ConversationDto, myId: string): Conversation {
  const group = dto.kind === 'group';
  const saved = isSavedDto(dto, myId);
  const peer = dto.peer;
  const name = saved
    ? 'Избранное'
    : group
      ? (dto.title?.trim() || 'Группа')
      : (peer?.display_name || peer?.email || 'Собеседник');
  const last = dto.last_message;

  return {
    id: dto.id,
    kind: group ? 'group' : 'direct',
    title: group ? (dto.title ?? null) : null,
    role: dto.role ?? 'member',
    membersCount: saved ? 1 : group ? dto.members_count : 2,
    peerId: saved ? myId || null : (peer?.id ?? null),
    peerEmail: saved ? null : (peer?.email ?? null),
    avatarUrl: saved ? null : group ? (dto.avatar_url ?? null) : (peer?.avatar_url ?? null),
    username: saved ? null : group ? null : (peer?.username ?? null),
    name,
    initials: initialsOf(name),
    preview: last ? previewOf(last, group, myId) : '',
    unread: saved ? 0 : dto.unread,
    pinnedMessageId: dto.pinned_message_id ?? null,
    pinnedMessage: dto.pinned_message
      ? toMessage(dto.pinned_message, myId)
      : null,
    firstUnreadId: saved ? null : (dto.first_unread_id ?? null),
    muted: dto.muted === true,
    saved,
    online: saved ? false : group ? false : peer?.online === true,
    lastSeen: saved ? null : group ? null : (peer?.last_seen ?? null),
    folderId: null,
    archived: false,
    deleteName: name,
    memberSince: saved ? 0 : group ? 0 : (peer?.created_at ?? 0),
    sharedChats: 1,
    messages: [],
    updatedAt: dto.updated_at,
    hasMore: false,
    oldestId: null,
    prefetched: [],
    loaded: false,
    loading: false,
    loadingOlder: false,
    typing: false,
    lastReadUpTo: null,
    peerDeleted: saved ? false : group ? false : peer?.deleted_at != null,
  };
}

function toGroupMember(dto: GroupMemberDto): GroupMember {
  return {
    id: dto.user.id,
    name: dto.user.display_name || dto.user.username || 'Участник',
    username: dto.user.username ?? null,
    avatarUrl: dto.user.avatar_url ?? null,
    online: dto.user.online === true,
    lastSeen: dto.user.last_seen ?? null,
    role: dto.role,
  };
}

class ChatsStore {
  conversations = $state<Conversation[]>([]);
  folders = $state<UserFolder[]>([]);
  activeId = $state<string | null>(null);
  /** Оверлей поиска по сообщениям (M16). */
  searchOpen = $state(false);
  /** Сообщение, к которому перешли из поиска/цитаты: акцентная подсветка. */
  highlightId = $state<string | null>(null);
  /** Растёт при каждом запросе подсветки, даже если id тот же. */
  highlightSeq = $state(0);
  /** 'all', 'archive' или id пользовательской папки. */
  folder = $state<string>('all');
  /** На узком окне список и чат показываются по очереди. */
  mobileOpen = $state(false);
  profileOpen = $state(false);
  /** Панель участников группы; у direct не открывается. */
  membersOpen = $state(false);
  members = $state<GroupMember[]>([]);
  membersLoading = $state(false);
  membersError = $state<AppErrorBody | null>(null);
  pendingDeleteId = $state<string | null>(null);
  deleteError = $state<string | null>(null);
  deleting = $state(false);
  /** Ответ, который сейчас набирается: сообщение и его беседа. */
  replyTo = $state<{ conversationId: string; message: Message } | null>(null);
  loading = $state(false);
  error = $state<AppErrorBody | null>(null);
  /** M19: лента прижата к низу — новые сообщения сразу считаются прочитанными. */
  atBottom = $state(true);
  /** M19: снимок непрочитанных на момент выбора беседы для разделителя. */
  private openingUnread = $state(0);
  private openingFirstUnreadId = $state<string | null>(null);

  private started = false;
  private unsubEvent: (() => void) | null = null;
  private unsubState: (() => void) | null = null;
  private pendingSeq = 0;
  private refreshing: Promise<void> | null = null;
  private prefetching = new Set<string>();
  private lastTypingAt = new Map<string, number>();
  /** Беседы, где после реконнекта нужна догрузка при следующем открытии. */
  private needsRefresh = new Set<string>();
  private readTimers = new Map<string, number>();
  private readQueue = new Map<string, string>();
  private highlightTimer: number | null = null;
  /** Данные неудачной отправки для повторной попытки с тем же `client_id`. */
  private pendingSends = new Map<
    string,
    {
      conversationId: string;
      body: string;
      attachmentIds: string[];
      replyId: string | null;
      kind: ObjectKind | null;
      payload: ObjectPayload | null;
      /** M24: отправка стикера вместо текста/вложений. */
      stickerId?: string;
    }
  >();
  private lastState: ConnectionState = 'disconnected';

  constructor() {
    this.restore();
  }

  get filtered(): Conversation[] {
    if (this.folder === 'archive') {
      return this.conversations.filter((conversation) => conversation.archived);
    }

    if (this.folder !== 'all') {
      return this.conversations.filter(
        (conversation) =>
          !conversation.archived && conversation.folderId === this.folder,
      );
    }

    return this.conversations.filter((conversation) => !conversation.archived);
  }

  get unreadTotal(): number {
    return this.conversations
      .filter((conversation) => !conversation.archived)
      .reduce((sum, conversation) => sum + conversation.unread, 0);
  }

  get active(): Conversation | null {
    return this.conversations.find((item) => item.id === this.activeId) ?? null;
  }

  get activeMessages(): Message[] {
    return this.active?.messages ?? [];
  }

  get pendingDelete(): Conversation | null {
    return (
      this.conversations.find((item) => item.id === this.pendingDeleteId) ?? null
    );
  }

  /** Плашка ответа над композером; null — обычная отправка. */
  get reply(): ReplyView | null {
    const state = this.replyTo;
    if (!state) return null;

    const message = state.message;
    const conversation = this.find(state.conversationId);

    return {
      senderName:
        message.own
          ? (auth.user?.display_name ?? 'Вы')
          : (message.sender?.displayName ?? conversation?.name ?? 'Собеседник'),
      excerpt: message.text,
      hasAttachment: albumOf(message).length > 0,
      deleted: message.deleted === true,
    };
  }

  /** Поставить ответ на сообщение текущей беседы. */
  setReply(message: Message): void {
    const conversation = this.active;
    if (!conversation || isPending(message)) return;
    this.replyTo = { conversationId: conversation.id, message };
  }

  clearReply(): void {
    this.replyTo = null;
  }

  /** Подключение к ядру: поток событий, начальная загрузка списка. */
  async start(): Promise<void> {
    if (this.started) return;
    this.started = true;

    eventReminders.setOpenHandler((conversationId, messageId) => {
      void this.revealMessage(conversationId, messageId);
    });

    this.unsubEvent = transport.onEvent((event) => this.handleEvent(event));
    this.unsubState = transport.onState((state) => {
      const previous = this.lastState;
      this.lastState = state;
      connection.fromCore(state);

      // Первый online при старте уже покрыт загрузкой; догоняем только после разрыва.
      if (
        state === 'online' &&
        previous !== 'connecting' &&
        (previous === 'reconnecting' || previous === 'offline' || previous === 'disconnected')
      ) {
        this.onReconnected(null);
      }
    });
    connection.start();

    try {
      const state = await transport.streamStart();
      connection.fromCore(state);
    } catch (error) {
      connection.failed();
      this.error = toAppError(error);
    }

    await this.loadConversations();

    if (this.activeId) void this.open(this.activeId);
  }

  async stop(): Promise<void> {
    this.started = false;
    this.unsubEvent?.();
    this.unsubState?.();
    this.unsubEvent = null;
    this.unsubState = null;
    this.lastState = 'disconnected';
    this.needsRefresh.clear();
    for (const timer of this.readTimers.values()) window.clearTimeout(timer);
    this.readTimers.clear();
    this.readQueue.clear();
    this.pendingSends.clear();
    this.conversations = [];
    this.activeId = null;
    this.searchOpen = false;
    this.highlightId = null;
    if (this.highlightTimer !== null) {
      window.clearTimeout(this.highlightTimer);
      this.highlightTimer = null;
    }
    this.replyTo = null;
    this.mobileOpen = false;
    this.profileOpen = false;
    this.membersOpen = false;
    this.members = [];
    this.membersError = null;
    this.error = null;
    eventReminders.reset();
    eventReminders.setOpenHandler(null);

    try {
      await transport.streamStop();
    } catch {
      // Сокета уже нет — выходить из аккаунта это не мешает.
    }
  }

  async retry(): Promise<void> {
    connection.start();

    try {
      const state = await transport.streamStart();
      connection.fromCore(state);
      await this.loadConversations();
    } catch (error) {
      connection.failed();
      this.error = toAppError(error);
    }
  }

  async loadConversations(options: { silent?: boolean } = {}): Promise<void> {
    const silent = options.silent === true;
    if (!silent) {
      this.loading = true;
      this.error = null;
    }

    try {
      const items = await transport.listConversations();
      this.merge(items);
    } catch (error) {
      // Список не очищаем: показываем последнее известное и оставляем ошибку в `error`.
      this.error = toAppError(error);
      connection.noteError(error);
    } finally {
      if (!silent) this.loading = false;
    }
  }

  /**
   * Тихое обновление по фокусу окна: список и аватары догоняют сервер.
   * Не трогает `loading`, прокрутку и черновик композера; параллельные вызовы схлопываются.
   */
  async refresh(): Promise<void> {
    if (!this.started) return;
    if (this.refreshing) return;

    this.refreshing = this.loadConversations({ silent: true });

    try {
      await this.refreshing;
    } finally {
      this.refreshing = null;
    }

    if (this.activeId) await this.markRead(this.activeId);
  }

  /** Открытие чата: догрузка страницы (если ещё не было) и отметка прочитанного. */
  async open(id: string): Promise<void> {
    await this.ensureLoaded(id);
    const conversation = this.find(id);
    // В списке бесед закреплённое сообщение приходит только id — объект
    // подгружаем при открытии.
    if (conversation?.pinnedMessageId && !conversation.pinnedMessage) {
      try {
        const dto = await transport.getConversation(id);
        this.applyDto(conversation, dto);
      } catch (error) {
        connection.noteError(error);
      }
    }
    await this.markRead(id);
  }

  async ensureLoaded(id: string): Promise<void> {
    const conversation = this.find(id);
    if (!conversation) return;

    // После реконнекта список мог отстать: догружаем перед показом.
    if (conversation.loaded) {
      if (this.needsRefresh.delete(id)) await this.refreshConversation(id);
      return;
    }
    if (conversation.loading) return;

    conversation.loading = true;

    try {
      const page = await transport.pageMessages(id, { limit: PAGE_SIZE });
      const myId = this.myId();
      const incoming = page.items.map((message) => toMessage(message, myId));
      // Не заменяем массив: `message.new`, пришедшие за время запроса, должны остаться.
      conversation.messages = mergeMessages(conversation.messages, incoming);
      conversation.hasMore = page.has_more;
      conversation.oldestId =
        conversation.messages.find((message) => !isPending(message))?.id ?? null;
      conversation.loaded = true;
      this.updateTail(conversation);
      this.syncReminders(conversation);
    } catch (error) {
      this.error = toAppError(error);
      connection.noteError(error);
    } finally {
      conversation.loading = false;
    }

    void this.prefetchHistory(id);
  }

  /**
   * Догрузить историю, пока не найдено сообщение (переход к цитате).
   * `false` — сообщение не найдено или история кончилась.
   */
  async ensureLoadedUntil(conversationId: string, messageId: string): Promise<boolean> {
    const conversation = this.find(conversationId);
    if (!conversation) return false;

    await this.ensureLoaded(conversationId);

    // Фоновая догрузка может уже содержать нужное сообщение — вливаем её.
    if (conversation.prefetched.length > 0) {
      conversation.messages = mergeMessages(conversation.messages, conversation.prefetched);
      conversation.prefetched = [];
      this.updateOldest(conversation);
      this.syncReminders(conversation);
    }

    if (conversation.messages.some((message) => message.id === messageId)) return true;

    // Предохранитель от сервера, который всегда отвечает `has_more`.
    let guard = 0;

    while (conversation.hasMore && guard < 200) {
      guard += 1;
      const before = conversation.oldestId;
      if (!before) break;

      try {
        const page = await transport.pageMessages(conversationId, {
          before,
          limit: PAGE_SIZE,
        });
        const myId = this.myId();
        const previous = conversation.messages;
        const seen = new Set(previous.map((message) => message.id));
        const older = page.items
          .filter((message) => !seen.has(message.id))
          .map((message) => toMessage(message, myId));

        conversation.messages = mergeMessages(previous, older);
        if (older.length > 0) {
          conversation.oldestId = older[0].id;
        }
        conversation.hasMore = page.has_more;
        this.syncReminders(conversation);

        if (conversation.messages.some((message) => message.id === messageId)) {
          return true;
        }
        // Сервер повторил уже известную страницу — дальше не продвинемся.
        if (older.length === 0 || page.items.length === 0) break;
      } catch (error) {
        connection.noteError(error);
        return false;
      }
    }

    return conversation.messages.some((message) => message.id === messageId);
  }

  /**
   * Фоновая догрузка истории после открытия: до `PREFETCH_PAGES` страниц.
   * Кладёт их в `prefetched`, а не в DOM, поэтому прокрутка и позиция не меняются.
   * Останавливается, если беседу закрыли или историю уже всю подтянули.
   */
  private async prefetchHistory(id: string): Promise<void> {
    if (this.prefetching.has(id)) return;
    this.prefetching.add(id);

    try {
      const conversation = this.find(id);
      if (!conversation || !conversation.hasMore || !conversation.oldestId) return;

      for (let pages = 0; pages < PREFETCH_PAGES; pages += 1) {
        if (this.activeId !== id) return;

        const before = conversation.oldestId;
        if (!before || !conversation.hasMore) return;

        const page = await transport.pageMessages(id, { before, limit: PAGE_SIZE });
        const seen = new Set(
          [...conversation.prefetched, ...conversation.messages].map((message) => message.id),
        );
        const myId = this.myId();
        const older = page.items
          .filter((message) => !seen.has(message.id))
          .map((message) => toMessage(message, myId));

        if (older.length > 0) {
          conversation.prefetched = [...older, ...conversation.prefetched];
          conversation.oldestId = older[0].id;
        }

        conversation.hasMore = page.has_more;

        // Пустая страница (дубликаты после параллельной догрузки) — дальше не крутимся.
        if (older.length === 0 || !conversation.hasMore) return;
      }
    } catch (error) {
      connection.noteError(error);
    } finally {
      this.prefetching.delete(id);
    }
  }

  /** Догрузка истории вверх. Возвращает true, если сообщения добавились. */
  async loadOlder(): Promise<boolean> {
    const conversation = this.active;
    if (!conversation || !conversation.loaded) return false;
    if (conversation.loadingOlder) return false;

    // Сначала отдаём то, что уже принесла фоновая догрузка — без сети.
    if (conversation.prefetched.length > 0) {
      const chunk = conversation.prefetched.splice(-PAGE_SIZE);
      conversation.messages = sortMessages([...chunk, ...conversation.messages]);
      this.syncReminders(conversation);
      return chunk.length > 0;
    }

    if (!conversation.hasMore) return false;

    const before =
      conversation.oldestId ??
      conversation.messages.find((message) => !isPending(message))?.id ??
      null;
    if (!before) return false;

    conversation.loadingOlder = true;

    try {
      const page = await transport.pageMessages(conversation.id, {
        before,
        limit: PAGE_SIZE,
      });
      const seen = new Set(conversation.messages.map((message) => message.id));
      const myId = this.myId();
      const older = page.items
        .filter((message) => !seen.has(message.id))
        .map((message) => toMessage(message, myId));

      if (older.length > 0) {
        conversation.messages = sortMessages([...older, ...conversation.messages]);
        conversation.oldestId = older[0].id;
      }

      conversation.hasMore = page.has_more;

      this.syncReminders(conversation);
      return older.length > 0;
    } catch (error) {
      this.error = toAppError(error);
      connection.noteError(error);
      return false;
    } finally {
      conversation.loadingOlder = false;
    }
  }

  async markRead(id: string): Promise<void> {
    const conversation = this.find(id);
    if (!conversation || !conversation.loaded) return;

    const last = [...conversation.messages].reverse().find((message) => !isPending(message));
    conversation.unread = 0;
    conversation.firstUnreadId = null;
    if (!last || conversation.lastReadUpTo === last.id) return;

    conversation.lastReadUpTo = last.id;

    // В окне 500 мс шлём один POST, но максимальный прочитанный id.
    const queued = this.readQueue.get(id);
    if (!queued || last.id > queued) this.readQueue.set(id, last.id);
    if (this.readTimers.has(id)) return;

    this.readTimers.set(
      id,
      window.setTimeout(() => this.flushRead(id), READ_DEBOUNCE_MS),
    );
  }

  private flushRead(id: string): void {
    this.readTimers.delete(id);
    const upTo = this.readQueue.get(id);
    this.readQueue.delete(id);
    if (!upTo) return;

    void transport.markRead(id, upTo).catch((error) => {
      const conversation = this.find(id);
      if (conversation?.lastReadUpTo === upTo) conversation.lastReadUpTo = null;
      connection.noteError(error);
    });
  }

  /** `typing` в поток: не чаще одного кадра в 2 с на беседу. */
  notifyTyping(): void {
    const conversation = this.active;
    if (!conversation) return;

    const now = Date.now();
    const last = this.lastTypingAt.get(conversation.id) ?? 0;
    if (now - last < TYPING_THROTTLE_MS) return;

    this.lastTypingAt.set(conversation.id, now);
    void transport.sendTyping(conversation.id).catch((error) => connection.noteError(error));
  }

  /**
   * Удаление сообщения: `me` — скрыть только у себя, `all` — пометить удалённым
   * у обоих (текст заменяется на «Сообщение удалено»).
   */
  async deleteMessage(id: string, scope: DeleteScope): Promise<void> {
    const conversation = this.active;
    if (!conversation) return;

    const message = conversation.messages.find((item) => item.id === id);
    if (!message) return;

    await transport.deleteMessage(id, scope);

    if (scope === 'all') {
      message.deleted = true;
      message.text = '';
      message.attachments = [];
      message.attachment = null;
      if (conversation.pinnedMessageId === id) {
        conversation.pinnedMessageId = null;
        conversation.pinnedMessage = null;
      }
    } else {
      conversation.messages = conversation.messages.filter((item) => item.id !== id);
    }

    eventReminders.remove(id);

    const last = conversation.messages[conversation.messages.length - 1];
    conversation.preview = last ? previewFor(conversation, last) : '';
  }

  /** M20: автор меняет текст; сервер вернёт сообщение с `edited_at`. */
  async editMessage(id: string, body: string): Promise<void> {
    const dto = await transport.editMessage(id, body);
    const edited = toMessage(dto, this.myId());

    for (const conversation of this.conversations) {
      const message = conversation.messages.find((item) => item.id === id);
      if (message) {
        message.text = edited.text;
        message.editedAt = edited.editedAt;
        message.excerpt = edited.excerpt;
        const last = conversation.messages[conversation.messages.length - 1];
        if (last?.id === id) conversation.preview = previewFor(conversation, message);
      }
      if (conversation.pinnedMessage?.id === id) {
        conversation.pinnedMessage = edited;
      }
    }
  }

  /** M20: закрепить (`messageId`) или открепить (`null`) сообщение беседы. */
  async pinMessage(conversationId: string, messageId: string | null): Promise<void> {
    const pinned = await transport.pinConversation(conversationId, messageId);
    const conversation = this.find(conversationId);
    if (!conversation) return;
    conversation.pinnedMessageId = pinned?.id ?? null;
    conversation.pinnedMessage = pinned ? toMessage(pinned, this.myId()) : null;
  }

  /**
   * Отправка: текст — подпись, может быть пустым, если есть вложения.
   * Объект M9 передаётся третьим аргументом и заменяет текст сообщения.
   */
  async send(
    text: string,
    attachments: Attachment[] = [],
    object?: { kind: ObjectKind; payload: ObjectPayload } | null,
  ): Promise<void> {
    const conversation = this.active;
    const body = text.trim();
    const files = attachments.filter(Boolean);
    if (!conversation || (!body && files.length === 0 && !object)) return;

    const preview = object
      ? objectPreview(object.kind, object.payload)
      : body || attachmentPreview(files);

    this.pendingSeq += 1;
    const pending: Message = {
      id: `pending-${this.pendingSeq}`,
      text: object ? '' : body,
      sentAt: Date.now(),
      own: true,
      kind: object?.kind ?? 'text',
      payload: object?.payload ?? null,
      status: 'sending',
      clientId: newClientId(),
      attachment: files[0] ?? null,
      attachments: files,
    } as Message;

    conversation.messages.push(pending);
    conversation.preview = preview;
    conversation.updatedAt = Math.max(conversation.updatedAt, pending.sentAt);
    this.sort();

    const replyId =
      this.replyTo &&
      this.replyTo.conversationId === conversation.id &&
      !this.replyTo.message.deleted
        ? this.replyTo.message.id
        : null;

    const payload = {
      conversationId: conversation.id,
      body: object ? '' : body,
      attachmentIds: files.map((item) => item.id),
      replyId,
      kind: object?.kind ?? null,
      payload: object?.payload ?? null,
    };
    this.pendingSends.set(pending.id, payload);

    await this.deliverPending(conversation, pending, payload);
  }

  /**
   * M24: отправка стикера. Пузыря нет, но локальная запись нужна для
   * мгновенного показа и «повторить» при ошибке.
   */
  async sendSticker(sticker: Sticker): Promise<void> {
    const conversation = this.active;
    if (!conversation) return;

    const pendingAttachment: Attachment = {
      id: sticker.id,
      name: 'sticker.webp',
      mime: 'image/webp',
      size: 0,
      kind: 'image',
      width: 512,
      height: 512,
      durationMs: null,
      waveform: null,
      sha: sticker.blobSha,
      thumb: null,
      expired: false,
    };

    this.pendingSeq += 1;
    const pending: Message = {
      id: `pending-${this.pendingSeq}`,
      text: '',
      sentAt: Date.now(),
      own: true,
      kind: 'sticker',
      sticker: {
        id: sticker.id,
        blobSha: sticker.blobSha,
        url: sticker.url,
        width: 512,
        height: 512,
      },
      status: 'sending',
      clientId: newClientId(),
      attachment: pendingAttachment,
      attachments: [pendingAttachment],
    } as Message;

    conversation.messages.push(pending);
    conversation.preview = 'Стикер';
    conversation.updatedAt = Math.max(conversation.updatedAt, pending.sentAt);
    this.sort();

    const payload = {
      conversationId: conversation.id,
      body: '',
      attachmentIds: [],
      replyId: null,
      kind: null,
      payload: null,
      stickerId: sticker.id,
    };
    this.pendingSends.set(pending.id, payload);

    await this.deliverPending(conversation, pending, payload);
  }

  /** Повторить неудачную отправку с тем же `client_id`: сервер не создаст дубль. */
  async retryPending(localId: string): Promise<void> {
    const found = this.findPending(localId);
    if (!found) return;

    const { conversation, message } = found;
    if (message.status === 'sending') return;

    const payload = this.pendingSends.get(localId) ?? {
      conversationId: conversation.id,
      body: message.text,
      attachmentIds: albumOf(message).map((item) => item.id),
      replyId: null,
      kind: null,
      payload: null,
      stickerId: message.sticker?.id,
    };

    if (!message.clientId) message.clientId = newClientId();
    message.status = 'sending';
    message.failReason = null;
    this.pendingSends.set(localId, payload);
    conversation.updatedAt = Math.max(conversation.updatedAt, message.sentAt);
    this.sort();

    await this.deliverPending(conversation, message, payload);
  }

  /** Убрать неудачное сообщение из ленты (текст хранится в pending до вызова). */
  discardPending(localId: string): void {
    const found = this.findPending(localId);
    if (!found) return;

    const { conversation } = found;
    conversation.messages = conversation.messages.filter(
      (message) => message.id !== localId,
    );
    this.pendingSends.delete(localId);

    const last = conversation.messages[conversation.messages.length - 1];
    conversation.preview = last ? previewFor(conversation, last) : '';
  }

  private async deliverPending(
    conversation: Conversation,
    pending: Message,
    payload: {
      conversationId: string;
      body: string;
      attachmentIds: string[];
      replyId: string | null;
      kind: ObjectKind | null;
      payload: ObjectPayload | null;
      stickerId?: string;
    },
  ): Promise<void> {
    try {
      const sent = payload.stickerId
        ? await transport.sendSticker(
            conversation.id,
            payload.stickerId,
            pending.clientId,
          )
        : await sendWithAttachments(
            conversation.id,
            payload.body,
            payload.attachmentIds,
            payload.replyId,
            [],
            pending.clientId,
            payload.kind,
            payload.payload,
          );
      conversation.messages = conversation.messages.filter(
        (message) => message.id !== pending.id,
      );
      this.pendingSends.delete(pending.id);
      for (const dto of sent) this.upsert(conversation, toSent(dto, this.myId()));
      if (this.replyTo?.conversationId === conversation.id) this.replyTo = null;
    } catch (error) {
      // Текст и вложения остаются в pending: UI покажет «повторить».
      const failed = conversation.messages.find((message) => message.id === pending.id);
      const failure = toAppError(error);
      if (failed) {
        failed.status = 'failed';
        failed.failReason = failure.message;
        failed.text = payload.body;
        failed.attachments = pending.attachments;
        failed.attachment = pending.attachment ?? null;
      }
      connection.noteError(error);
    }
  }

  private findPending(
    localId: string,
  ): { conversation: Conversation; message: Message } | null {
    for (const conversation of this.conversations) {
      const message = conversation.messages.find(
        (item) => item.id === localId && isPending(item),
      );
      if (message) return { conversation, message };
    }
    return null;
  }

  /**
   * Пересылка сообщений в другую беседу. Транспорт создаёт копии и возвращает
   * их; вставляем с дедупом по id — WS может доставить те же сообщения.
   */
  async forward(targetConversationId: string, messageIds: string[]): Promise<void> {
    const ids = [...new Set(messageIds.filter(Boolean))].filter(
      (id) => !id.startsWith('pending-'),
    ).slice(0, 20);
    if (ids.length === 0) return;

    const target = this.find(targetConversationId);
    const sent = await sendWithAttachments(targetConversationId, '', [], null, ids);

    if (!target) {
      await this.loadConversations({ silent: true });
      return;
    }

    for (const dto of sent) this.upsert(target, toSent(dto, this.myId()));
  }

  /** Голос по опросу: ответ сервера сразу применяется к сообщению. */
  async votePoll(messageId: string, options: number[]): Promise<void> {
    const poll = await transport.votePoll(messageId, options);
    this.applyPoll(messageId, poll);
  }

  /** Общий путь для ответа на голос и WS `message.poll`. */
  private applyPoll(messageId: string, poll: PollState): void {
    for (const conversation of this.conversations) {
      const message = conversation.messages.find((item) => item.id === messageId);
      if (message) {
        message.poll = poll;
        return;
      }
    }
  }

  /** M27: участие в событии; ответ сервера и WS применяются одним путём. */
  async attendEvent(messageId: string, status: AttendanceStatus | 'none'): Promise<void> {
    const attendance = await transport.attendEvent(messageId, status);
    this.applyAttendance(messageId, attendance);
  }

  /** M27: обновить счётчик и свой голос в ленте и планировщике. */
  private applyAttendance(messageId: string, attendance: AttendanceState): void {
    for (const conversation of this.conversations) {
      const message = conversation.messages.find((item) => item.id === messageId);
      if (!message) continue;
      message.attendance = attendance;
      eventReminders.syncMessage(conversation.id, message);
      return;
    }
  }

  /** Известный профиль по id: контакт в карточке и имя в ответе. */
  userById(
    id: string,
  ): { id: string; name: string; username: string | null; avatarUrl: string | null } | null {
    if (!id) return null;
    const me = auth.user;
    if (me?.id === id) {
      return {
        id,
        name: me.display_name || me.username || 'Вы',
        username: me.username ?? null,
        avatarUrl: me.avatar_url ?? null,
      };
    }

    for (const conversation of this.conversations) {
      if (conversation.peerId === id) {
        return {
          id,
          name: conversation.name,
          username: conversation.username,
          avatarUrl: conversation.avatarUrl,
        };
      }
      for (const message of conversation.messages) {
        if (message.sender?.id === id) {
          return {
            id,
            name: message.sender.displayName,
            username: message.sender.username,
            avatarUrl: message.sender.avatarUrl,
          };
        }
      }
    }

    return null;
  }

  /** Открыть (или создать) direct-беседу по id пользователя. */
  async openWithId(userId: string): Promise<void> {
    if (userId === this.myId()) {
      await this.openSaved();
      return;
    }
    const dto = await transport.openConversation(userId);
    this.mergeOne(dto);
    this.select(dto.id);
    await this.open(dto.id);
  }

  /** M18: открыть личную беседу «Избранное». */
  async openSaved(): Promise<void> {
    const conversation = await this.ensureSaved();
    this.select(conversation.id);
    await this.open(conversation.id);
  }

  /** Создать/найти «Избранное», не переключая активную беседу. */
  private async ensureSaved(): Promise<Conversation> {
    const dto = await transport.openSaved();
    this.mergeOne(dto);
    const conversation = this.find(dto.id);
    if (!conversation) throw new Error('Не удалось открыть «Избранное».');
    return conversation;
  }

  /** M18: переслать сообщения в «Избранное» без выбора получателя. */
  async saveToSaved(messageIds: string[]): Promise<void> {
    const ids = [...new Set(messageIds.filter(Boolean))]
      .filter((id) => !id.startsWith('pending-'))
      .slice(0, 20);
    if (ids.length === 0) return;

    const conversation = await this.ensureSaved();
    await this.forward(conversation.id, ids);
  }

  /** Открыть (или создать) чат с найденным пользователем. */
  async openWith(user: User): Promise<void> {
    const dto = await transport.openConversation(user.email || user.id);
    this.mergeOne(dto);
    this.select(dto.id);
    await this.open(dto.id);
  }

  private myId(): string {
    return auth.user?.id ?? '';
  }

  private find(id: string): Conversation | null {
    return this.conversations.find((item) => item.id === id) ?? null;
  }

  private merge(items: ConversationDto[]): void {
    const existing = new Map(this.conversations.map((item) => [item.id, item]));
    const myId = this.myId();
    const next: Conversation[] = [];

    for (const dto of items) {
      const previous = existing.get(dto.id);
      if (previous) {
        this.applyDto(previous, dto);
        next.push(previous);
      } else {
        next.push(toConversation(dto, myId));
      }
    }

    this.conversations = next;
    this.applyLocalMeta();
    this.sort();

    if (this.activeId && !this.find(this.activeId)) {
      this.activeId = this.conversations[0]?.id ?? null;
    }

    if (!this.activeId) {
      this.activeId = this.conversations[0]?.id ?? null;
    }
  }

  private mergeOne(dto: ConversationDto): void {
    const existing = this.find(dto.id);
    if (existing) {
      this.applyDto(existing, dto);
    } else {
      this.conversations.push(toConversation(dto, this.myId()));
    }

    this.sort();
  }

  /** Превью и `updatedAt` по последнему сообщению; меньшим временем не перезаписываем. */
  private updateTail(conversation: Conversation): void {
    const last = conversation.messages[conversation.messages.length - 1];
    if (!last) return;

    conversation.preview = previewFor(conversation, last);
    conversation.updatedAt = Math.max(conversation.updatedAt, last.sentAt);
  }

  private updateOldest(conversation: Conversation): void {
    const oldest = conversation.messages.find((message) => !isPending(message));
    conversation.oldestId = oldest?.id ?? null;
  }

  /** После реконнекта/`hello`: активную беседу догоняем сразу, остальные — при открытии. */
  private onReconnected(lastSeenId: string | null): void {
    for (const conversation of this.conversations) {
      this.needsRefresh.add(conversation.id);
    }

    const activeId = this.activeId;
    if (!activeId) return;

    this.needsRefresh.delete(activeId);
    void this.refreshConversation(activeId, lastSeenId);
  }

  /** Последняя страница (или всё после `after`) без дублей и без стирания pending. */
  private async refreshConversation(
    id: string,
    after: string | null = null,
  ): Promise<void> {
    const conversation = this.find(id);
    if (!conversation || !conversation.loaded) return;

    try {
      const page = await transport.pageMessages(
        id,
        after ? { after, limit: PAGE_SIZE } : { limit: PAGE_SIZE },
      );
      const myId = this.myId();
      conversation.messages = mergeMessages(
        conversation.messages,
        page.items.map((message) => toMessage(message, myId)),
      );
      conversation.loaded = true;
      this.updateTail(conversation);
      this.syncReminders(conversation);
    } catch (error) {
      // Не теряем пометку: следующее открытие попробует снова.
      this.needsRefresh.add(id);
      connection.noteError(error);
    }
  }

  private applyDto(conversation: Conversation, dto: ConversationDto): void {
    const group = dto.kind === 'group';
    const saved = isSavedDto(dto, this.myId());
    const peer = dto.peer;
    const name = saved
      ? 'Избранное'
      : group
        ? (dto.title?.trim() || conversation.title?.trim() || 'Группа')
        : (peer?.display_name || peer?.email || 'Собеседник');

    conversation.kind = saved ? 'direct' : group ? 'group' : 'direct';
    conversation.title = group ? (dto.title ?? null) : null;
    conversation.role = dto.role ?? 'member';
    conversation.membersCount = saved ? 1 : group ? dto.members_count : 2;
    conversation.peerId = saved ? this.myId() || null : (peer?.id ?? null);
    conversation.peerEmail = saved ? null : (peer?.email ?? null);
    conversation.avatarUrl = saved
      ? null
      : group
        ? (dto.avatar_url ?? null)
        : (peer?.avatar_url ?? null);
    conversation.username = saved ? null : group ? null : (peer?.username ?? null);
    conversation.muted = dto.muted === true;
    conversation.saved = saved;
    conversation.pinnedMessageId = dto.pinned_message_id ?? null;
    if (dto.pinned_message !== undefined) {
      conversation.pinnedMessage = dto.pinned_message
        ? toMessage(dto.pinned_message, this.myId())
        : null;
    } else if (conversation.pinnedMessage?.id !== conversation.pinnedMessageId) {
      conversation.pinnedMessage = null;
    }
    conversation.online = saved ? false : group ? false : peer?.online === true;
    conversation.lastSeen = saved ? null : group ? null : (peer?.last_seen ?? null);
    conversation.name = name;
    conversation.initials = initialsOf(name);
    conversation.deleteName = name;
    conversation.peerDeleted = saved ? false : group ? false : peer?.deleted_at != null;
    conversation.memberSince = saved ? 0 : group ? 0 : (peer?.created_at ?? 0);
    // Локальное время могло уйти вперёд после отправки — меньшим не перезаписываем.
    conversation.updatedAt = Math.max(conversation.updatedAt, dto.updated_at);

    if (saved) {
      conversation.unread = 0;
    } else if (conversation.id !== this.activeId) {
      conversation.unread = dto.unread;
    }
    conversation.firstUnreadId = saved
      ? null
      : (dto.first_unread_id ?? (dto.unread > 0 ? conversation.firstUnreadId : null));

    if (!conversation.loaded) {
      conversation.preview = dto.last_message
        ? previewOf(dto.last_message, group, this.myId())
        : '';
    }
  }

  private upsert(conversation: Conversation, message: Message): void {
    const index = conversation.messages.findIndex((item) => item.id === message.id);

    if (index >= 0) {
      conversation.messages[index] = { ...conversation.messages[index], ...message };
    } else {
      conversation.messages.push(message);
    }

    conversation.messages = sortMessages(conversation.messages);
    conversation.preview = previewFor(conversation, message);
    conversation.updatedAt = Math.max(conversation.updatedAt, message.sentAt);
    this.sort();
    eventReminders.syncMessage(conversation.id, message);
  }

  /** M27: восстановить таймеры после загрузки/догрузки истории. */
  private syncReminders(conversation: Conversation): void {
    eventReminders.syncMessages(conversation.id, conversation.messages);
  }

  private handleEvent(event: StreamEvent): void {
    connection.online();

    switch (event.t) {
      case 'message.new':
        this.onMessageNew(event.message);
        break;
      case 'message.edited':
        this.onMessageEdited(event.message);
        break;
      case 'message.delivered':
        this.onDelivered(event.conversation_id, event.ids);
        break;
      case 'message.read':
        this.onRead(event.conversation_id, event.up_to);
        break;
      case 'message.failed':
        this.onFailed(event.conversation_id, event.id, event.reason);
        break;
      case 'message.poll':
        this.applyPoll(event.id, event.poll);
        break;
      case 'message.event':
        this.applyAttendance(event.id, event.attendance);
        break;
      case 'event.reminder':
        eventReminders.handleFrame(event);
        break;
      case 'conversation.updated':
        void this.onConversationUpdated(event.id);
        break;
      case 'presence':
        this.onPresence(event.user_id, event.online);
        break;
      case 'typing':
        this.onTyping(event.conversation_id, event.user_id);
        break;
      case 'hello':
        // Сервер подтвердил соединение: догоняем пропущенное.
        this.onReconnected(event.last_seen_id ?? null);
        break;
      default:
        break;
    }
  }

  /** M20: автор отредактировал сообщение; обновляем ленту и закреп. */
  private onMessageEdited(dto: MessageDto): void {
    const conversation = this.find(dto.conversation_id);
    if (!conversation) return;

    const edited = toMessage(dto, this.myId());
    const message = conversation.messages.find((item) => item.id === dto.id);
    if (message) {
      message.text = edited.text;
      message.editedAt = edited.editedAt;
      message.excerpt = edited.excerpt;
      const last = conversation.messages[conversation.messages.length - 1];
      if (last?.id === dto.id) conversation.preview = previewFor(conversation, message);
    }
    if (conversation.pinnedMessageId === dto.id) {
      conversation.pinnedMessage = edited;
    }
  }

  private onMessageNew(dto: MessageDto): void {
    // Пустой/битый кадр не должен превращаться в фантомный пузырь.
    if (!dto || typeof dto.id !== 'string' || !dto.id) {
      console.warn('message.new без id', dto);
      return;
    }

    const conversation = this.find(dto.conversation_id);

    if (!conversation) {
      void this.loadConversations();
      return;
    }

    const myId = this.myId();
    const message = toMessage(dto, myId);
    const system = message.kind === 'system';
    const wasActive = conversation.id === this.activeId;
    const focused = isWindowFocused();

    this.upsert(conversation, message);

    if (message.own) {
      const clientId = dto.client_id;
      const sentIds = new Set(albumOf(message).map((item) => item.id));
      conversation.messages = conversation.messages.filter((item) => {
        if (!isPending(item)) return true;
        // Основной путь: pending и `message.new` связаны одним `client_id`.
        if (clientId && item.clientId) return item.clientId !== clientId;
        // Старые/чужие pending без client_id — прежняя эвристика.
        if (sentIds.size > 0) return !albumOf(item).some((attachment) => sentIds.has(attachment.id));
        return item.text !== message.text;
      });
    } else if (system) {
      // Системные сообщения не входят в непрочитанные и не уведомляют.
    } else if (wasActive && focused && this.atBottom) {
      conversation.unread = 0;
      void this.markRead(conversation.id);
    } else {
      conversation.unread += 1;
      if (!conversation.firstUnreadId) conversation.firstUnreadId = message.id;
    }

    if (!message.own && !system) {
      void transport.sendDelivered([dto.id]).catch((error) => connection.noteError(error));
      if (!wasActive || !focused) this.notifyIncoming(conversation, dto);
    }
  }

  /** Тост о чужом сообщении; клик открывает беседу. */
  private notifyIncoming(conversation: Conversation, dto: MessageDto): void {
    const id = conversation.id;
    // M17: mute гасит тост, но упоминание важнее — его показываем всегда.
    const mentioned = Array.isArray(dto.mentions) && dto.mentions.includes(this.myId());
    if (conversation.muted && !mentioned) return;

    notifications.notify({
      key: dto.id,
      title: conversation.name,
      body: previewOf(dto, conversation.kind === 'group', this.myId()).slice(0, 120),
      onClick: () => {
        layout.setTab('chats');
        if (route.isAdmin) route.navigate('/chats');
        this.select(id);
        if (typeof window !== 'undefined') window.focus();
      },
    });
  }

  private onDelivered(conversationId: string, ids: string[]): void {
    const conversation = this.find(conversationId);
    if (!conversation) return;

    const set = new Set(ids);

    for (const message of conversation.messages) {
      if (!set.has(message.id) || message.status === 'failed') continue;
      if (STATUS_RANK[message.status ?? 'sent'] < STATUS_RANK.delivered) {
        message.status = 'delivered';
      }
    }
  }

  private onRead(conversationId: string, upTo: string): void {
    const conversation = this.find(conversationId);
    if (!conversation) return;

    for (const message of conversation.messages) {
      if (!message.own || isPending(message) || message.id > upTo) continue;
      if (message.status !== 'failed') message.status = 'read';
    }
  }

  private onFailed(conversationId: string, id: string, reason: string): void {
    const conversation = this.find(conversationId);
    if (!conversation) return;

    const message = conversation.messages.find((item) => item.id === id);
    if (!message) return;

    message.status = 'failed';
    message.failReason = reason;
  }

  private onPresence(userId: string, online: boolean): void {
    for (const conversation of this.conversations) {
      if (conversation.peerId !== userId) continue;
      conversation.online = online;
      // Время последнего входа приходит в DTO (обновление списка), не выдумываем его.
    }
  }

  private onTyping(conversationId: string, userId: string): void {
    const conversation = this.find(conversationId);
    if (!conversation || conversation.peerId !== userId) return;

    conversation.typing = true;

    const current = typingTimers.get(conversationId);
    if (current) window.clearTimeout(current);

    typingTimers.set(
      conversationId,
      window.setTimeout(() => {
        conversation.typing = false;
        typingTimers.delete(conversationId);
      }, TYPING_MS),
    );
  }

  private sort(): void {
    this.conversations = [...this.conversations].sort(
      (a, b) => b.updatedAt - a.updatedAt,
    );
  }

  private restore(): void {
    try {
      const raw = localStorage.getItem(STORAGE_KEY);
      if (!raw) return;

      const data = JSON.parse(raw) as Partial<StoredState>;

      if (Array.isArray(data.folders)) {
        this.folders = data.folders.filter(
          (folder) =>
            folder &&
            typeof folder.id === 'string' &&
            typeof folder.name === 'string' &&
            folder.name.trim().length >= 1 &&
            folder.name.trim().length <= 24,
        );
      }
    } catch {
      // Повреждённое состояние папок не мешает работать с чатами.
    }
  }

  /** Локальные папки и архив живут только на этом компьютере. */
  private persist(): void {
    try {
      const conversations: Record<string, StoredChatMeta> = {};

      for (const conversation of this.conversations) {
        conversations[conversation.id] = {
          folderId: conversation.folderId,
          archived: conversation.archived,
        };
      }

      const state: StoredState = { folders: this.folders, conversations };
      localStorage.setItem(STORAGE_KEY, JSON.stringify(state));
    } catch {
      // Настройки не сохранились — текущая сессия продолжает работать.
    }
  }

  /** Применить сохранённые папки/архив к пришедшим с сервера диалогам. */
  applyLocalMeta(): void {
    try {
      const raw = localStorage.getItem(STORAGE_KEY);
      if (!raw) return;

      const data = JSON.parse(raw) as Partial<StoredState>;
      const meta = data.conversations;
      if (!meta || typeof meta !== 'object') return;

      const folderIds = new Set(this.folders.map((folder) => folder.id));

      for (const conversation of this.conversations) {
        const saved = meta[conversation.id];
        if (!saved) continue;
        conversation.archived = saved.archived === true;
        conversation.folderId =
          typeof saved.folderId === 'string' && folderIds.has(saved.folderId)
            ? saved.folderId
            : null;
      }
    } catch {
      // Ничего: папки просто останутся пустыми.
    }
  }

  setFolder(folder: string): void {
    this.folder = folder;
    this.profileOpen = false;

    if (this.activeId && !this.filtered.some((item) => item.id === this.activeId)) {
      this.activeId = this.filtered[0]?.id ?? null;
    }
  }

  createFolder(name: string): boolean {
    const trimmed = name.trim();
    if (trimmed.length < 1 || trimmed.length > 24) return false;
    if (
      this.folders.some(
        (folder) => folder.name.toLocaleLowerCase('ru-RU') === trimmed.toLocaleLowerCase('ru-RU'),
      )
    ) {
      return false;
    }

    const id = `folder-${Date.now()}`;
    this.folders.push({ id, name: trimmed });
    this.persist();
    this.setFolder(id);
    return true;
  }

  renameFolder(id: string, name: string): boolean {
    const trimmed = name.trim();
    if (trimmed.length < 1 || trimmed.length > 24) return false;

    const folder = this.folders.find((item) => item.id === id);
    if (!folder) return false;

    const duplicate = this.folders.some(
      (item) =>
        item.id !== id &&
        item.name.toLocaleLowerCase('ru-RU') === trimmed.toLocaleLowerCase('ru-RU'),
    );
    if (duplicate) return false;

    folder.name = trimmed;
    this.persist();
    return true;
  }

  deleteFolder(id: string): void {
    this.folders = this.folders.filter((folder) => folder.id !== id);

    for (const conversation of this.conversations) {
      if (conversation.folderId === id) conversation.folderId = null;
    }

    if (this.folder === id) this.setFolder('all');
    this.persist();
  }

  select(id: string): void {
    this.activeId = id;
    this.mobileOpen = true;
    this.profileOpen = false;
    this.membersOpen = false;
    this.members = [];
    this.membersError = null;
    this.replyTo = null;

    const conversation = this.find(id);
    if (conversation) {
      // M19: ChatView снимет снимок до того, как open() отправит mark_read.
      this.openingUnread = conversation.unread;
      this.openingFirstUnreadId = conversation.firstUnreadId;
      conversation.unread = 0;
    }

    void this.open(id);
  }

  /** M19: снимок непрочитанных на момент открытия беседы (одноразовый). */
  consumeOpeningUnread(): { unread: number; firstId: string | null } {
    const snapshot = {
      unread: this.openingUnread,
      firstId: this.openingFirstUnreadId,
    };
    this.openingUnread = 0;
    this.openingFirstUnreadId = null;
    return snapshot;
  }

  back(): void {
    this.mobileOpen = false;
    this.profileOpen = false;
  }

  openSearch(): void {
    this.searchOpen = true;
  }

  closeSearch(): void {
    this.searchOpen = false;
  }

  /** Подсветить сообщение акцентом на ~2 секунды. */
  flashMessage(messageId: string): void {
    if (this.highlightTimer !== null) window.clearTimeout(this.highlightTimer);
    this.highlightId = messageId;
    this.highlightSeq += 1;
    this.highlightTimer = window.setTimeout(() => {
      this.highlightTimer = null;
      if (this.highlightId === messageId) this.highlightId = null;
    }, 2000);
  }

  /**
   * Переход из поиска: открыть беседу, догрузить историю до сообщения,
   * затем подсветить его. Возвращает `false`, если сообщение недоступно.
   */
  async revealMessage(conversationId: string, messageId: string): Promise<boolean> {
    this.searchOpen = false;
    if (!this.find(conversationId)) return false;

    // Сначала открываем беседу, затем переключаем вид: ChatView не начнёт
    // собственную догрузку и не обгонит поиск.
    await this.open(conversationId);

    this.activeId = conversationId;
    this.mobileOpen = true;
    this.profileOpen = false;
    this.membersOpen = false;
    this.members = [];
    this.membersError = null;
    this.replyTo = null;

    const conversation = this.find(conversationId);
    if (conversation) conversation.unread = 0;

    const found = await this.ensureLoadedUntil(conversationId, messageId);
    if (found) this.flashMessage(messageId);
    return found;
  }

  toggleArchive(id: string): void {
    const conversation = this.find(id);
    if (!conversation) return;

    const index = this.filtered.findIndex((item) => item.id === id);
    conversation.archived = !conversation.archived;

    if (this.activeId === id && !this.filtered.some((item) => item.id === id)) {
      const next = this.filtered[index] ?? this.filtered[index - 1] ?? this.filtered[0];
      this.activeId = next?.id ?? null;
      this.profileOpen = false;
    }

    this.persist();
  }

  askDelete(id: string): void {
    this.pendingDeleteId = id;
    this.deleteError = null;
  }

  cancelDelete(): void {
    this.pendingDeleteId = null;
    this.deleteError = null;
  }

  async confirmDelete(): Promise<void> {
    const id = this.pendingDeleteId;
    if (!id || this.deleting) return;

    this.deleting = true;
    this.deleteError = null;

    try {
      await transport.deleteConversation(id);
      this.pendingDeleteId = null;
      this.remove(id);
    } catch (error) {
      // Беседа остаётся: сервер её не скрыл.
      this.deleteError = toAppError(error).message;
      connection.noteError(error);
    } finally {
      this.deleting = false;
    }
  }

  remove(id: string): void {
    const index = this.filtered.findIndex((item) => item.id === id);
    this.conversations = this.conversations.filter((item) => item.id !== id);

    if (this.activeId === id) {
      const next = this.filtered[index] ?? this.filtered[index - 1] ?? this.filtered[0];
      this.activeId = next?.id ?? null;
      this.profileOpen = false;
    }

    this.persist();
  }

  openProfile(): void {
    if (this.active) this.profileOpen = true;
  }

  closeProfile(): void {
    this.profileOpen = false;
  }

  /** true — текущий пользователь может добавлять/удалять участников и менять название. */
  get canManageGroup(): boolean {
    const role = this.active?.role;
    return role === 'owner' || role === 'admin';
  }

  openMembers(): void {
    const conversation = this.active;
    if (!conversation || conversation.kind !== 'group') return;
    this.profileOpen = false;
    this.membersOpen = true;
    void this.loadMembers(conversation.id);
  }

  closeMembers(): void {
    this.membersOpen = false;
  }

  /** Участники для попапа упоминаний: грузим один раз при первом `@`. */
  async ensureMembers(id: string): Promise<void> {
    const conversation = this.find(id);
    if (!conversation || conversation.kind !== 'group' || this.activeId !== id) return;
    if (this.members.length > 0 || this.membersLoading) return;
    await this.loadMembers(id);
  }

  async loadMembers(id: string): Promise<void> {
    const conversation = this.find(id);
    if (!conversation || conversation.kind !== 'group') return;

    this.membersLoading = true;
    this.membersError = null;

    try {
      const items = await transport.groupMembers(id);
      // Пока грузили, могли открыть другую группу.
      if (this.activeId === id) this.members = items.map(toGroupMember);
    } catch (error) {
      if (this.activeId === id) this.membersError = toAppError(error);
      connection.noteError(error);
    } finally {
      this.membersLoading = false;
    }
  }

  /** Создать группу и сразу открыть её. */
  async createGroup(title: string, memberIds: string[]): Promise<Conversation> {
    const dto = await transport.createGroup(title, memberIds);
    this.mergeOne(dto);
    this.select(dto.id);
    await this.open(dto.id);
    await this.loadMembers(dto.id);
    return (this.find(dto.id) ?? toConversation(dto, this.myId())) as Conversation;
  }

  async addMember(userId: string): Promise<void> {
    const conversation = this.active;
    if (!conversation || conversation.kind !== 'group' || !this.canManageGroup) return;

    const member = await transport.addGroupMember(conversation.id, userId);
    if (!this.members.some((item) => item.id === member.user.id)) {
      this.members = [...this.members, toGroupMember(member)];
    }
    conversation.membersCount = Math.max(conversation.membersCount, this.members.length);
  }

  /** Удаление участника; удаление себя — выход из группы. */
  async removeMember(userId: string): Promise<void> {
    const conversation = this.active;
    if (!conversation || conversation.kind !== 'group') return;

    await transport.removeGroupMember(conversation.id, userId);

    if (userId === this.myId()) {
      this.membersOpen = false;
      this.remove(conversation.id);
      return;
    }

    this.members = this.members.filter((item) => item.id !== userId);
    conversation.membersCount = Math.max(0, conversation.membersCount - 1);
  }

  /** Выйти из группы; owner получит `owner_cannot_leave` от сервера. */
  async leaveGroup(): Promise<void> {
    const conversation = this.active;
    if (!conversation || conversation.kind !== 'group') return;
    await this.removeMember(this.myId());
  }

  async renameGroup(title: string): Promise<void> {
    const conversation = this.active;
    if (!conversation || conversation.kind !== 'group' || !this.canManageGroup) return;

    await transport.renameGroup(conversation.id, title);
    conversation.title = title;
    conversation.name = title;
    conversation.initials = initialsOf(title);
    conversation.deleteName = title;
  }

  /** Смена аватара группы: только owner/admin, обновляет список и заголовок. */
  async setGroupAvatar(bytes: Uint8Array, contentType: string): Promise<void> {
    const conversation = this.active;
    if (!conversation || conversation.kind !== 'group' || !this.canManageGroup) return;

    const dto = await transport.uploadGroupAvatar(conversation.id, bytes, contentType);
    this.mergeOne(dto);
  }

  /** Удаление аватара группы: только owner/admin. */
  async removeGroupAvatar(): Promise<void> {
    const conversation = this.active;
    if (!conversation || conversation.kind !== 'group' || !this.canManageGroup) return;

    await transport.deleteGroupAvatar(conversation.id);
    const dto = await transport.getConversation(conversation.id);
    this.mergeOne(dto);
  }

  /** M17: уведомления по беседе. Сервер присылает беседу после PATCH. */
  async setMuted(conversationId: string, muted: boolean): Promise<void> {
    const conversation = this.find(conversationId);
    if (!conversation) return;

    const previous = conversation.muted;
    conversation.muted = muted;
    try {
      const dto = await transport.setConversationMute(conversationId, muted);
      this.mergeOne(dto);
    } catch (error) {
      conversation.muted = previous;
      connection.noteError(error);
    }
  }

  async toggleMute(conversationId: string): Promise<void> {
    const conversation = this.find(conversationId);
    if (!conversation) return;
    await this.setMuted(conversationId, !conversation.muted);
  }

  /** `conversation.updated`: перезапрашиваем беседу и участников открытой группы. */
  private async onConversationUpdated(id: string): Promise<void> {
    try {
      const dto = await transport.getConversation(id);
      this.mergeOne(dto);
    } catch (error) {
      const failure = toAppError(error);
      // Удалённый из группы сразу получает 404 — убираем беседу из списка.
      if (failure.code === 'not_found') {
        if (this.find(id)) this.remove(id);
        return;
      }
      connection.noteError(error);
      return;
    }

    if (this.activeId === id && this.membersOpen) await this.loadMembers(id);
  }
}

export const chats = new ChatsStore();
