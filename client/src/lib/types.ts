export type Tab = 'chats' | 'settings' | 'profile';

export type ThemeMode = 'system' | 'dark' | 'light';
export type ResolvedTheme = 'dark' | 'light';

export type IconName =
  | 'chats'
  | 'settings'
  | 'user'
  | 'users'
  | 'back'
  | 'send'
  | 'clock'
  | 'check'
  | 'check-check'
  | 'alert'
  | 'more'
  | 'close'
  | 'plus'
  | 'search'
  | 'down'
  | 'copy'
  | 'bookmark'
  | 'pin'
  | 'edit'
  | 'mic'
  | 'trash'
  | 'play'
  | 'pause';

export type MessageStatus = 'sending' | 'sent' | 'delivered' | 'read' | 'failed';

/** `messages.kind` из контракта §6: текст, вложение, системное или объект M9. */
export type MessageKind =
  | 'text'
  | 'image'
  | 'video'
  | 'audio'
  | 'file'
  | 'system'
  | 'event'
  | 'geo'
  | 'poll'
  | 'contact'
  | 'sticker'
  | 'other';

/** Объекты M9, которые клиент умеет отправлять. */
export type ObjectKind = 'event' | 'geo' | 'poll' | 'contact';

/** `event` payload (контракт §5 «Сообщения-объекты»). */
export interface EventPayload {
  title: string;
  /** Unix-время начала, мс. */
  starts_at: number;
  ends_at: number | null;
  location: string | null;
  note: string | null;
}

/** `geo` payload. */
export interface GeoPayload {
  lat: number;
  lon: number;
  label: string | null;
}

/** `poll` payload. */
export interface PollPayload {
  question: string;
  options: string[];
  multiple: boolean;
}

/** `contact` payload: только id, имя берётся из известных профилей. */
export interface ContactPayload {
  user_id: string;
}

export type ObjectPayload = EventPayload | GeoPayload | PollPayload | ContactPayload;

/** M27: голос за событие. */
export type AttendanceStatus = 'going' | 'declined';

/** M27: участие в событии (`attendance` в DTO и WS `message.event`). */
export interface AttendanceState {
  /** Сколько человек идут (`going`). */
  count: number;
  /** Мой голос; null — не голосовал. */
  my_status: AttendanceStatus | null;
}

/** Агрегат голосов (`poll` в DTO сообщения и WS `message.poll`). */
export interface PollState {
  votes: number[];
  total: number;
  /** Индексы, выбранные текущим пользователем; пусто — ещё не голосовал. */
  my_vote: number[];
}

/** SPEC-FILES §5: `messages.kind` для сообщения с вложением. */
export type AttachmentKind = 'image' | 'video' | 'audio' | 'file';

/** Inline-иконки вложения: скрепка, тип, действия. */
export type AttachmentGlyphName =
  | 'paperclip'
  | 'file'
  | 'image'
  | 'video'
  | 'download'
  | 'open'
  | 'play';

/** SPEC-FILES §5, контракт §6: `attachment` в объекте сообщения. */
export interface Attachment {
  id: string;
  name: string;
  mime: string;
  size: number;
  kind: AttachmentKind;
  width: number | null;
  height: number | null;
  durationMs: number | null;
  /** M21: сэмплы громкости 0–100; null — старые аудио без волны. */
  waveform: number[] | null;
  /** `blob_sha` — адрес содержимого; по нему строятся URL, кэш и локальная копия. */
  sha: string;
  /** `thumb` — путь превью; null — превью не сгенерировано. */
  thumb: string | null;
  /** Блоб удалён по TTL: метаданные есть, содержимого нет. */
  expired: boolean;
}

/** M24: стикер из личного набора. */
export interface Sticker {
  id: string;
  blobSha: string;
  url: string;
  createdAt: number;
}

/** M24: личный набор стикеров. `hidden` скрывает из пикера, но не удаляет. */
export interface StickerPack {
  id: string;
  title: string;
  hidden: boolean;
  stickers: Sticker[];
}

/** M24: публичная форма стикера в `message.payload`. */
export interface StickerRef {
  id: string;
  blobSha: string;
  url: string;
  width: number | null;
  height: number | null;
}

/** Контракт §6: своя сессия из `GET /auth/sessions`. */
export interface AuthSession {
  id: string;
  user_id: string;
  ua: string | null;
  ip: string | null;
  /** M23: стабильный id устройства; null — сессия до v16. */
  device_id: string | null;
  /** M23: «Windows · приложение»; null — сессия до v16. */
  device_name: string | null;
  created_at: number;
  expires_at: number;
  current: boolean;
}

/** Контракт §5: снимок сообщения, на которое отвечают. */
export interface Reply {
  id: string;
  senderId: string;
  senderName: string;
  kind: AttachmentKind | 'text';
  /** Тело, схлопнутые пробелы, не длиннее 120 символов. */
  excerpt: string;
  hasAttachment: boolean;
  /** Оригинал удалён для всех уже после отправки ответа. */
  deleted: boolean;
}

/** Роль участника группы (контракт §6). */
export type GroupRole = 'owner' | 'admin' | 'member';

/** Публичный профиль отправителя в сообщении группы (`message.sender`). */
export interface MessageSender {
  id: string;
  displayName: string;
  username: string | null;
  avatarUrl: string | null;
  online: boolean;
  lastSeen: number | null;
}

/** Участник группы из `GET /conversations/{id}/members`. */
export interface GroupMember {
  id: string;
  name: string;
  username: string | null;
  avatarUrl: string | null;
  online: boolean;
  lastSeen: number | null;
  role: GroupRole;
}

/** Контракт §5: автор пересланного сообщения. */
export interface ForwardedAuthor {
  id: string;
  displayName: string;
  username?: string | null;
  avatarUrl?: string | null;
}

export interface Message {
  id: string;
  text: string;
  /** Unix-время отправки, мс. */
  sentAt: number;
  /** M20: Unix-время последнего редактирования, мс; null — не редактировалось. */
  editedAt?: number | null;
  own: boolean;
  /** `system` — служебная строка группы; старые сообщения без `kind` — текст. */
  kind?: MessageKind;
  /** JSON-payload объекта M9; null у текста и вложений. */
  payload?: ObjectPayload | null;
  /** M24: стикер сообщения; null у остальных типов. */
  sticker?: StickerRef | null;
  /** Агрегат голосов у опроса; обновляется по WS `message.poll`. */
  poll?: PollState | null;
  /** M27: участие в событии; null у остальных типов. */
  attendance?: AttendanceState | null;
  /** Серверная выдержка для списка чатов и уведомлений. */
  excerpt?: string;
  /** Публичный профиль автора у чужих сообщений; у direct может отсутствовать. */
  sender?: MessageSender | null;
  /** M28: автор разрешил пересылку этого сообщения текущему пользователю. */
  canForward?: boolean;
  status?: MessageStatus;
  /**
   * Клиентский ULID отправки. По нему pending схлопывается с пришедшим
   * `message.new`, даже если текст успели отредактировать или вложений несколько.
   */
  clientId?: string;
  /** Причина `failed` от сервера; у локальной ошибки — текст ошибки. */
  failReason?: string | null;
  /** Сообщение удалено «у всех»: вместо текста — «Сообщение удалено». */
  deleted?: boolean;
  /** Вложение из `attachment`; null — обычный текст. */
  attachment?: Attachment | null;
  /** Все вложения сообщения. */
  attachments?: Attachment[];
  /** Ответ на сообщение; null — обычное сообщение. */
  replyTo?: Reply | null;
  /** Автор пересланного; повторная пересылка сохраняет первого. */
  forwardedFrom?: ForwardedAuthor | null;
  /** Общий ULID пачки пересылки; null — не пересылка. */
  forwardBatchId?: string | null;
  /** M17: id упомянутых участников группы. */
  mentions?: string[];
}

/** Контракт v10: попадание поиска по сообщениям (`GET /messages/search`). */
export interface SearchHit {
  id: string;
  conversationId: string;
  /** Unix-время отправки, мс. */
  sentAt: number;
  senderId: string;
  senderName: string;
  /** Фрагмент с маркерами совпадения (`<...>` или «...»). */
  snippet: string;
}

export interface SearchOptions {
  conversationId?: string;
  /** ULID: искать до этого сообщения (пагинация). */
  before?: string;
  limit?: number;
}

export interface SearchResults {
  items: SearchHit[];
  hasMore: boolean;
}

export interface UserFolder {
  id: string;
  name: string;
}

export interface Conversation {
  id: string;
  kind: 'direct' | 'group';
  /** Название группы; null у direct. */
  title: string | null;
  /** Роль текущего пользователя в группе; у direct — `member`. */
  role: GroupRole;
  /** Число участников группы; у direct — 2. */
  membersCount: number;
  /** id собеседника; null у групп. */
  peerId: string | null;
  /** email собеседника; у групп пусто. */
  peerEmail: string | null;
  /** Аватар собеседника из `user_public.avatar_url`. */
  avatarUrl: string | null;
  /** Публичный ник собеседника; null — не задан. */
  username: string | null;
  name: string;
  initials: string;
  preview: string;
  unread: number;
  /** M20: id закреплённого сообщения; null — ничего не закреплено. */
  pinnedMessageId: string | null;
  /** M20: полное закреплённое сообщение открытой беседы. */
  pinnedMessage?: Message | null;
  /** M19: id первого непрочитанного сообщения; null — непрочитанных нет. */
  firstUnreadId: string | null;
  /** M17: уведомления по беседе выключены текущим пользователем. */
  muted: boolean;
  /** M18: личная беседа «Избранное» — direct с самим собой. */
  saved: boolean;
  online: boolean;
  /** Unix-время последнего входа, мс; null — сервер не знает. */
  lastSeen: number | null;
  /** Пользовательская папка; null — вне папок. */
  folderId: string | null;
  archived: boolean;
  /** Имя собеседника для диалога удаления. */
  deleteName: string;
  /** Unix-время регистрации собеседника, мс. */
  memberSince: number;
  /** Число общих чатов. */
  sharedChats: number;
  messages: Message[];
  /** Unix-время последнего сообщения, мс. */
  updatedAt: number;
  /** Есть ли ещё история до самого старого загруженного (в том числе буферизованного) сообщения. */
  hasMore: boolean;
  /** Самое старое сообщение, до которого дошла догрузка; `before` для следующей страницы. */
  oldestId: string | null;
  /** Фоновая догрузка: страницы, ещё не вставленные в DOM. Старые — в начале. */
  prefetched: Message[];
  loaded: boolean;
  loading: boolean;
  loadingOlder: boolean;
  /** Собеседник печатает; гаснет через 3 с без события. */
  typing: boolean;
  /** Последний id, отправленный в `conversation_read`. */
  lastReadUpTo: string | null;
  /** Собеседник удалён. */
  peerDeleted: boolean;
}

export interface Session {
  id: string;
  ua: string;
  ip: string;
  /** Unix-время создания, мс. */
  createdAt: number;
  /** Unix-время истечения, мс. */
  expiresAt: number;
  current: boolean;
}

export type Role = 'admin' | 'user';

export interface User {
  id: string;
  email: string;
  display_name: string;
  username?: string | null;
  avatar_url?: string | null;
  role: Role;
  disabled: boolean;
  deleted_at: number | null;
  created_at: number;
  last_seen: number | null;
}

export interface AuthConfig {
  registration: 'open' | 'invite' | 'closed';
  signup_code_required: boolean;
  bootstrap_required: boolean;
}

export interface AppErrorBody {
  code: string;
  message: string;
  request_id: string | null;
}

export interface SettingsView {
  server_url: string;
  connected: boolean;
  session_cleared?: boolean;
}

export interface ContactCodeView {
  code: string;
  expires_at: number;
}

/** Публичная карточка пригласившего (M8): без email и служебных полей. */
export interface InviteInviter {
  id: string;
  display_name: string;
  username: string | null;
  avatar_url: string | null;
}

/** Публичная карточка группы в приглашении (M15): без участников и служебных полей. */
export interface InviteConversation {
  id: string;
  title: string | null;
  membersCount: number;
  avatarUrl: string | null;
}

/** `GET /api/v1/invites/{code}`. */
export interface InviteInfo {
  valid: boolean;
  used: boolean;
  expires_at: number | null;
  inviter: InviteInviter | null;
  /** Группа для группового кода; `null`/нет поля — direct-приглашение. */
  conversation?: InviteConversation | null;
}

/** `POST /api/v1/invites`. */
export interface CreatedInvite {
  code: string;
  url: string;
  expires_at: number;
}
