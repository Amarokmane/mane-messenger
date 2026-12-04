import { listen } from '@tauri-apps/api/event';
import { convertFileSrc } from '@tauri-apps/api/core';
import type {
  AttachmentDto,
  ConnectionState,
  ContactCode,
  ConversationDto,
  GifDto,
  GroupMemberDto,
  LinkPreviewDto,
  MessageDto,
  MessagePage,
  Appearance,
  AppearanceEnvelope,
  BackgroundPreset,
  PushConfig,
  PushSubscriptionInput,
  PrivacyEffect,
  PrivacyException,
  PrivacyRuleName,
  PrivacyRules,
  PrivacyView,
  StickerDto,
  StickerPackDto,
  StreamEvent,
  UserDto,
} from './api-types';
import type {
  AdminAuditResponse,
  AdminBlobsResponse,
  AdminInvite,
  AdminInvitesResponse,
  AdminMetricsResponse,
  AdminSessionsResponse,
  AdminStats,
  AdminUploadsResponse,
  AdminUsersResponse,
  ResetToken,
} from './admin/types';
import { hasTauriBridge, invoke } from './ipc';
import type { DeviceInfo } from './device';
import type {
  AttendanceState,
  AttendanceStatus,
  AuthConfig,
  AuthSession,
  CreatedInvite,
  InviteInfo,
  ObjectKind,
  ObjectPayload,
  PollState,
  SearchOptions,
  SearchResults,
  SettingsView,
  Sticker,
  StickerPack,
  User,
} from './types';
import { WebTransport } from './web-transport';

/**
 * Единственный путь UI к ядру. Компоненты и сторы не вызывают invoke/fetch сами.
 * В Tauri методы уходят в Rust-команды, в браузере — в HTTP/WebSocket того же origin.
 */

interface ItemsResponse<T> {
  items: T[];
}

export interface PageOptions {
  before?: string;
  after?: string;
  limit?: number;
}

/** Контракт §6: «у себя» скрывает только у текущего пользователя, «у всех» — у обоих. */
export type DeleteScope = 'me' | 'all';

/** Превью внешней ссылки (контракт §5 «Превью ссылок»). */
export type LinkPreview = LinkPreviewDto;

export interface AuthRegisterInput {
  email: string;
  displayName: string;
  password: string;
  code?: string;
}

/** `PATCH /api/v1/me`: отсутствующее поле не меняется (контракт §5). */
export interface ProfileUpdate {
  displayName?: string;
  username?: string;
}

/**
 * Превью GIF в памяти: повторный показ того же id не ходит в сеть.
 * Значение — промис, чтобы параллельные плитки не дублировали запрос.
 */
const gifPreviewCache = new Map<string, Promise<string>>();

function cachedGifPreview(id: string, load: () => Promise<string>): Promise<string> {
  const cached = gifPreviewCache.get(id);
  if (cached) return cached;

  const pending = load();
  gifPreviewCache.set(id, pending);
  pending.catch(() => {
    if (gifPreviewCache.get(id) === pending) gifPreviewCache.delete(id);
  });
  return pending;
}

/** Контракт §6 / SPEC-FILES §5: вложение в ответе `complete` и в сообщении. */
export type { AttachmentDto } from './api-types';

/** Прогресс чанковой загрузки: `sent`/`total` в байтах. */
export type UploadProgressHandler = (sent: number, total: number) => void;

export interface Transport {
  // auth
  authConfig(): Promise<AuthConfig>;
  authLogin(email: string, password: string, device?: DeviceInfo): Promise<User>;
  authRegister(input: AuthRegisterInput, device?: DeviceInfo): Promise<User>;
  resetPassword(email: string, token: string, newPassword: string): Promise<void>;
  authMe(): Promise<User>;
  updateMe(input: ProfileUpdate): Promise<User>;
  authRestore(): Promise<User | null>;
  authLogout(): Promise<void>;
  authSessions(): Promise<AuthSession[]>;
  authSessionRevoke(sessionId: string): Promise<void>;
  authPasswordChange(currentPassword: string, newPassword: string): Promise<void>;

  // settings
  settingsGet(): Promise<SettingsView>;
  settingsSetServerUrl(url: string): Promise<SettingsView>;

  // privacy (контракт §5 «Конфиденциальность», M28)
  getPrivacy(): Promise<PrivacyView>;
  updatePrivacy(rules: Partial<PrivacyRules>): Promise<PrivacyRules>;
  setPrivacyException(
    subjectId: string,
    rule: PrivacyRuleName,
    effect: PrivacyEffect,
  ): Promise<PrivacyException>;
  deletePrivacyException(subjectId: string, rule: PrivacyRuleName): Promise<void>;

  // appearance (контракт §5 «Внешний вид»)
  appearanceGet(): Promise<AppearanceEnvelope>;
  appearancePut(appearance: Appearance): Promise<AppearanceEnvelope>;
  backgroundsList(): Promise<BackgroundPreset[]>;
  /** URL пресета: в браузере прямой, в Tauri — data URL из Rust. */
  backgroundUrl(id: string): Promise<string>;

  // push (контракт §5 «Web Push»)
  pushConfig(): Promise<PushConfig>;
  pushSubscribe(subscription: PushSubscriptionInput): Promise<void>;
  pushUnsubscribe(endpoint: string): Promise<void>;
  pushTest(): Promise<void>;

  // chat
  listConversations(): Promise<ConversationDto[]>;
  getConversation(conversationId: string): Promise<ConversationDto>;
  /** M18: личная беседа «Избранное» — direct с самим собой. */
  openSaved(): Promise<ConversationDto>;
  openConversation(peer: string): Promise<ConversationDto>;
  pageMessages(conversationId: string, options?: PageOptions): Promise<MessagePage>;
  /** Поиск по сообщениям (контракт v10, M16). */
  searchMessages(query: string, options?: SearchOptions): Promise<SearchResults>;
  /** Группы (контракт §6). */
  createGroup(title: string, memberIds: string[]): Promise<ConversationDto>;
  groupMembers(conversationId: string): Promise<GroupMemberDto[]>;
  addGroupMember(conversationId: string, userId: string): Promise<GroupMemberDto>;
  removeGroupMember(conversationId: string, userId: string): Promise<void>;
  renameGroup(conversationId: string, title: string): Promise<void>;
  /** `PATCH /api/v1/conversations/{id}/mute`: вернуть обновлённую беседу (M17). */
  setConversationMute(conversationId: string, muted: boolean): Promise<ConversationDto>;
  /** `PUT /api/v1/conversations/{id}/avatar`: сырые байты, owner/admin. */
  uploadGroupAvatar(
    conversationId: string,
    bytes: Uint8Array,
    contentType: string,
  ): Promise<ConversationDto>;
  /** `DELETE /api/v1/conversations/{id}/avatar`: только owner/admin. */
  deleteGroupAvatar(conversationId: string): Promise<void>;
  sendMessage(
    conversationId: string,
    body: string,
    attachmentIds?: string[],
    replyToId?: string | null,
    forwardIds?: string[],
    clientId?: string,
    kind?: ObjectKind,
    payload?: ObjectPayload | null,
  ): Promise<MessageDto[]>;
  /** `POST /api/v1/messages/{id}/vote`: заменить свой набор голосов. */
  votePoll(messageId: string, options: number[]): Promise<PollState>;
  /** M27: `POST /api/v1/messages/{id}/attend`; `none` снимает голос. */
  attendEvent(messageId: string, status: AttendanceStatus | 'none'): Promise<AttendanceState>;
  markRead(conversationId: string, upTo: string): Promise<void>;
  deleteConversation(conversationId: string): Promise<void>;
  deleteMessage(messageId: string, scope: DeleteScope): Promise<void>;
  /** `PATCH /api/v1/messages/{id}`: автор меняет текст (M20). */
  editMessage(messageId: string, body: string): Promise<MessageDto>;
  /** `PATCH /api/v1/conversations/{id}/pin`: null открепляет (M20). */
  pinConversation(
    conversationId: string,
    messageId: string | null,
  ): Promise<MessageDto | null>;
  sendDelivered(ids: string[]): Promise<void>;
  sendTyping(conversationId: string): Promise<void>;
  uploadAvatar(bytes: Uint8Array, contentType: string): Promise<string | null>;

  // files (SPEC-FILES §4, §8)
  /** M21: `meta` — длительность и волна голосового для `complete`. */
  uploadAttachment(
    file: File,
    onProgress?: UploadProgressHandler,
    meta?: { durationMs?: number; waveform?: number[] },
  ): Promise<AttachmentDto>;
  attachmentPath(sha: string): Promise<string | null>;
  attachmentDownload(sha: string): Promise<unknown>;
  attachmentOpen(sha: string): Promise<unknown>;
  attachmentSave(sha: string, name: string): Promise<string | null>;
  blobUrl(sha: string): string | Promise<string | null>;
  thumbUrl(sha: string): string | Promise<string | null>;

  // gifs (контракт §5 «GIF»)
  gifsSearch(query: string, limit?: number): Promise<GifDto[]>;
  gifToAttachment(id: string): Promise<AttachmentDto>;
  /** Превью: в браузере object URL, в Tauri — `data:` URL из Rust. */
  gifPreview(id: string): Promise<string>;

  // stickers (M24)
  stickerPacks(): Promise<StickerPack[]>;
  createStickerPack(title: string): Promise<StickerPack>;
  updateStickerPack(
    id: string,
    patch: { title?: string; hidden?: boolean },
  ): Promise<StickerPack>;
  deleteStickerPack(id: string): Promise<void>;
  addSticker(packId: string, blobSha: string): Promise<Sticker>;
  deleteSticker(id: string): Promise<void>;
  /** Отправка стикера сообщением `kind='sticker'`. */
  sendSticker(
    conversationId: string,
    stickerId: string,
    clientId?: string,
  ): Promise<MessageDto[]>;

  // links (контракт §5 «Превью ссылок»)
  /** Браузер — новая вкладка, Tauri — системный браузер. */
  openUrl(url: string): Promise<void>;
  /** `null` — сервер не нашёл превью (204) или запрос не удался. */
  linkPreview(url: string): Promise<LinkPreview | null>;

  searchUsers(query: string): Promise<UserDto[]>;
  createContactCode(): Promise<ContactCode>;
  resolveContactCode(code: string): Promise<UserDto>;

  // invites (M8, M15)
  createInvite(): Promise<CreatedInvite>;
  inviteInfo(code: string): Promise<InviteInfo>;
  /** `POST /invites/{code}/accept` → id беседы. Идемпотентно для того же пользователя. */
  acceptInvite(code: string): Promise<string>;
  /** `POST /conversations/{id}/invites` — многоразовая ссылка в группу. */
  createGroupInvite(conversationId: string): Promise<CreatedInvite>;

  // admin
  adminUsers(query: string, before: string | null, limit: number): Promise<AdminUsersResponse>;
  adminUserDisable(userId: string, disabled: boolean, confirmPassword: string): Promise<void>;
  adminUserResetPassword(userId: string, confirmPassword: string): Promise<ResetToken>;
  adminUserDelete(userId: string, confirmEmail: string, confirmPassword: string): Promise<void>;
  adminSessions(): Promise<AdminSessionsResponse>;
  adminSessionRevoke(sessionId: string, confirmPassword: string): Promise<void>;
  adminUserConversations(userId: string): Promise<ConversationDto[]>;
  adminConversationMessages(
    conversationId: string,
    before?: string,
    limit?: number,
  ): Promise<MessagePage>;
  adminInvites(): Promise<AdminInvitesResponse>;
  adminInviteCreate(confirmPassword: string): Promise<AdminInvite>;
  adminStats(): Promise<AdminStats>;
  adminMetrics(minutes?: number): Promise<AdminMetricsResponse>;
  adminAudit(before: string | null, limit: number): Promise<AdminAuditResponse>;
  adminBlobs(before: string | null, limit: number): Promise<AdminBlobsResponse>;
  adminBlobDelete(sha: string, confirmPassword: string): Promise<void>;
  adminUploads(): Promise<AdminUploadsResponse>;
  adminUploadCancel(id: string, confirmPassword: string): Promise<void>;

  // stream
  streamStart(): Promise<ConnectionState>;
  streamStop(): Promise<void>;
  onEvent(handler: (event: StreamEvent) => void): () => void;
  onState(handler: (state: ConnectionState) => void): () => void;
}

function itemsOf<T>(raw: ItemsResponse<T> | T[] | null | undefined): T[] {
  if (!raw) return [];
  if (Array.isArray(raw)) return raw;
  return Array.isArray(raw.items) ? raw.items : [];
}

function unwrap<T>(raw: T | { [key: string]: unknown }, key: string): T {
  if (raw && typeof raw === 'object' && key in raw) {
    return (raw as Record<string, T>)[key];
  }

  return raw as T;
}

/** `{message, messages}`: вся пачка отправки; `message`, если `messages` пуст. */
function unwrapMessages(
  raw:
    | MessageDto
    | MessageDto[]
    | { message?: MessageDto | null; messages?: MessageDto[] },
): MessageDto[] {
  // Tauri возвращает `Vec<Message>` — это массив, а не один DTO.
  if (Array.isArray(raw)) return raw;

  if (raw && typeof raw === 'object' && ('message' in raw || 'messages' in raw)) {
    const envelope = raw as { message?: MessageDto | null; messages?: MessageDto[] };
    if (Array.isArray(envelope.messages) && envelope.messages.length > 0) {
      return envelope.messages;
    }
    if (envelope.message) return [envelope.message];
    return [];
  }

  return [raw as MessageDto];
}

function parsePayload<T>(payload: unknown): T | null {
  if (typeof payload === 'string') {
    try {
      return JSON.parse(payload) as T;
    } catch {
      return null;
    }
  }

  if (payload && typeof payload === 'object') return payload as T;
  return null;
}

const CONNECTION_STATES: ConnectionState[] = [
  'disconnected',
  'connecting',
  'online',
  'reconnecting',
  'offline',
];

function stateOf(payload: unknown): ConnectionState | null {
  const parsed = parsePayload<{ state?: unknown } | string>(payload);
  const value = typeof parsed === 'string' ? parsed : parsed?.state;

  return typeof value === 'string' && CONNECTION_STATES.includes(value as ConnectionState)
    ? (value as ConnectionState)
    : null;
}

/** base64 для запасного пути: файл выбран в webview, пути на диске нет. */
function toBase64(bytes: Uint8Array): string {
  let binary = '';
  const chunk = 0x8000;
  for (let offset = 0; offset < bytes.length; offset += chunk) {
    binary += String.fromCharCode(...bytes.subarray(offset, offset + chunk));
  }
  return btoa(binary);
}

/** Сервер отдаёт `blob_sha`; UI адресует файл по `sha`. */
function withSha(raw: AttachmentDto): AttachmentDto {
  return { ...raw, sha: raw.sha ?? raw.blob_sha };
}

/** M24: DTO стикера → camelCase для UI. */
export function toSticker(raw: StickerDto): Sticker {
  return {
    id: raw.id,
    blobSha: raw.blob_sha,
    url: raw.url,
    createdAt: raw.created_at,
  };
}

export function toStickerPack(raw: StickerPackDto): StickerPack {
  return {
    id: raw.id,
    title: raw.title,
    hidden: raw.hidden,
    stickers: (raw.stickers ?? []).map(toSticker),
  };
}

/** Подписка на событие окна; возвращает функцию отписки. Без Tauri — no-op. */
function subscribe<T>(event: string, handler: (payload: T) => void): () => void {
  let unlisten: (() => void) | null = null;
  let cancelled = false;

  try {
    void listen<T>(event, (message) => handler(message.payload))
      .then((stop) => {
        if (cancelled) stop();
        else unlisten = stop;
      })
      .catch(() => {
        // Событий нет — приложение продолжает работать на командах.
      });
  } catch {
    // Мост событий недоступен (браузер, тесты).
  }

  return () => {
    cancelled = true;
    unlisten?.();
  };
}

class TauriTransport implements Transport {
  authConfig(): Promise<AuthConfig> {
    return invoke<AuthConfig>('auth_config');
  }

  authLogin(email: string, password: string, device?: DeviceInfo): Promise<User> {
    return invoke<User>('auth_login', {
      email,
      password,
      deviceId: device?.id,
      deviceName: device?.name,
    });
  }

  authRegister(input: AuthRegisterInput, device?: DeviceInfo): Promise<User> {
    return invoke<User>('auth_register', {
      email: input.email.trim(),
      password: input.password,
      displayName: input.displayName.trim(),
      code: input.code?.trim() || undefined,
      deviceId: device?.id,
      deviceName: device?.name,
    });
  }

  async resetPassword(email: string, token: string, newPassword: string): Promise<void> {
    await invoke<null>('auth_reset_password', {
      email: email.trim(),
      token: token.trim(),
      newPassword,
    });
  }

  authMe(): Promise<User> {
    return invoke<User>('auth_me');
  }

  updateMe(input: ProfileUpdate): Promise<User> {
    return invoke<User>('me_update', {
      displayName: input.displayName ?? null,
      username: input.username ?? null,
    });
  }

  authRestore(): Promise<User | null> {
    return invoke<User | null>('auth_restore');
  }

  async authLogout(): Promise<void> {
    await invoke<null>('auth_logout');
  }

  async authSessions(): Promise<AuthSession[]> {
    const raw = await invoke<ItemsResponse<AuthSession> | AuthSession[]>('sessions_list');
    return itemsOf(raw);
  }

  async authSessionRevoke(sessionId: string): Promise<void> {
    await invoke<null>('session_revoke', { sessionId });
  }

  async authPasswordChange(currentPassword: string, newPassword: string): Promise<void> {
    await invoke<null>('password_change', { currentPassword, newPassword });
  }

  settingsGet(): Promise<SettingsView> {
    return invoke<SettingsView>('settings_get');
  }

  settingsSetServerUrl(url: string): Promise<SettingsView> {
    return invoke<SettingsView>('settings_set_server_url', { url });
  }

  getPrivacy(): Promise<PrivacyView> {
    return invoke<PrivacyView>('privacy_get');
  }

  async updatePrivacy(rules: Partial<PrivacyRules>): Promise<PrivacyRules> {
    const raw = await invoke<{ rules: PrivacyRules }>('privacy_update', { rules });
    return raw.rules;
  }

  async setPrivacyException(
    subjectId: string,
    rule: PrivacyRuleName,
    effect: PrivacyEffect,
  ): Promise<PrivacyException> {
    const raw = await invoke<{ exception: PrivacyException } | PrivacyException>(
      'privacy_set_exception',
      { subjectId, rule, effect },
    );
    return 'exception' in raw ? raw.exception : raw;
  }

  async deletePrivacyException(subjectId: string, rule: PrivacyRuleName): Promise<void> {
    await invoke<null>('privacy_delete_exception', { subjectId, rule });
  }

  appearanceGet(): Promise<AppearanceEnvelope> {
    return invoke<AppearanceEnvelope>('appearance_get');
  }

  appearancePut(appearance: Appearance): Promise<AppearanceEnvelope> {
    return invoke<AppearanceEnvelope>('appearance_put', { appearance });
  }

  async backgroundsList(): Promise<BackgroundPreset[]> {
    const raw = await invoke<ItemsResponse<BackgroundPreset> | BackgroundPreset[]>(
      'backgrounds_list',
    );
    return itemsOf(raw);
  }

  backgroundUrl(id: string): Promise<string> {
    return invoke<string>('background_url', { id });
  }

  pushConfig(): Promise<PushConfig> {
    return invoke<PushConfig>('push_config');
  }

  async pushSubscribe(subscription: PushSubscriptionInput): Promise<void> {
    await invoke<null>('push_subscribe', {
      endpoint: subscription.endpoint,
      p256dh: subscription.p256dh,
      auth: subscription.auth,
      ua: subscription.ua,
    });
  }

  async pushUnsubscribe(endpoint: string): Promise<void> {
    await invoke<null>('push_unsubscribe', { endpoint });
  }

  async pushTest(): Promise<void> {
    await invoke<null>('push_test');
  }

  async listConversations(): Promise<ConversationDto[]> {
    const raw = await invoke<ItemsResponse<ConversationDto> | ConversationDto[]>(
      'conversations_list',
    );
    return itemsOf(raw);
  }

  async openConversation(peer: string): Promise<ConversationDto> {
    const raw = await invoke<ConversationDto | { conversation: ConversationDto }>(
      'conversation_open',
      { peerEmail: peer },
    );
    return unwrap<ConversationDto>(raw, 'conversation');
  }

  async openSaved(): Promise<ConversationDto> {
    const raw = await invoke<ConversationDto | { conversation: ConversationDto }>(
      'conversation_self',
    );
    return unwrap<ConversationDto>(raw, 'conversation');
  }

  async getConversation(conversationId: string): Promise<ConversationDto> {
    const raw = await invoke<ConversationDto | { conversation: ConversationDto }>(
      'conversation_get',
      { conversationId },
    );
    return unwrap<ConversationDto>(raw, 'conversation');
  }

  async createGroup(title: string, memberIds: string[]): Promise<ConversationDto> {
    const raw = await invoke<ConversationDto | { conversation: ConversationDto }>(
      'group_create',
      { title, memberIds },
    );
    return unwrap<ConversationDto>(raw, 'conversation');
  }

  async groupMembers(conversationId: string): Promise<GroupMemberDto[]> {
    const raw = await invoke<ItemsResponse<GroupMemberDto>>('group_members', { conversationId });
    return itemsOf(raw);
  }

  async addGroupMember(conversationId: string, userId: string): Promise<GroupMemberDto> {
    const raw = await invoke<GroupMemberDto | { member: GroupMemberDto }>('group_member_add', {
      conversationId,
      userId,
    });
    return unwrap<GroupMemberDto>(raw, 'member');
  }

  async removeGroupMember(conversationId: string, userId: string): Promise<void> {
    await invoke<null>('group_member_remove', { conversationId, userId });
  }

  async renameGroup(conversationId: string, title: string): Promise<void> {
    await invoke<null>('group_rename', { conversationId, title });
  }

  async setConversationMute(
    conversationId: string,
    muted: boolean,
  ): Promise<ConversationDto> {
    const raw = await invoke<ConversationDto | { conversation: ConversationDto }>(
      'conversation_mute',
      { conversationId, muted },
    );
    return unwrap<ConversationDto>(raw, 'conversation');
  }

  async uploadGroupAvatar(
    conversationId: string,
    bytes: Uint8Array,
    contentType: string,
  ): Promise<ConversationDto> {
    // Rust-команда ждёт base64: бинарь через IPC без лишних зависимостей.
    const base64 = toBase64(bytes);
    const raw = await invoke<ConversationDto | { conversation: ConversationDto }>(
      'group_avatar_set',
      { conversationId, base64, contentType },
    );
    return unwrap<ConversationDto>(raw, 'conversation');
  }

  async deleteGroupAvatar(conversationId: string): Promise<void> {
    await invoke<null>('group_avatar_remove', { conversationId });
  }

  async pageMessages(
    conversationId: string,
    options: PageOptions = {},
  ): Promise<MessagePage> {
    const raw = await invoke<MessagePage>('messages_page', {
      conversationId,
      before: options.before,
      after: options.after,
      limit: options.limit ?? 50,
    });

    return {
      items: itemsOf(raw?.items),
      has_more: raw?.has_more === true,
    };
  }

  async searchMessages(
    query: string,
    options: SearchOptions = {},
  ): Promise<SearchResults> {
    interface RawHit {
      id: string;
      conversation_id: string;
      sent_at: number;
      sender_id: string;
      sender_name: string;
      snippet: string;
    }

    const raw = await invoke<{ items?: RawHit[]; has_more?: boolean }>(
      'messages_search',
      {
        q: query,
        conversationId: options.conversationId,
        before: options.before,
        limit: Math.min(Math.max(options.limit ?? 20, 1), 50),
      },
    );

    return {
      items: (raw?.items ?? []).map((hit) => ({
        id: hit.id,
        conversationId: hit.conversation_id,
        sentAt: hit.sent_at,
        senderId: hit.sender_id,
        senderName: hit.sender_name,
        snippet: hit.snippet,
      })),
      hasMore: raw?.has_more === true,
    };
  }

  async sendMessage(
    conversationId: string,
    body: string,
    attachmentIds: string[] = [],
    replyToId?: string | null,
    forwardIds: string[] = [],
    clientId?: string,
    kind?: ObjectKind,
    payload?: ObjectPayload | null,
  ): Promise<MessageDto[]> {
    const raw = await invoke<
      MessageDto[] | MessageDto | { message: MessageDto; messages?: MessageDto[] }
    >(
      'message_send',
      {
        conversationId,
        text: body,
        attachmentIds,
        replyToId: replyToId ?? null,
        forwardIds,
        // Rust-команда принимает client_id: повтор использует тот же ULID.
        clientId: clientId ?? null,
        // Объект M9: kind/payload уходят как есть, сервер валидирует схему.
        kind: kind ?? null,
        payload: payload ?? null,
      },
    );
    return unwrapMessages(raw);
  }

  async votePoll(messageId: string, options: number[]): Promise<PollState> {
    const raw = await invoke<PollState | { poll: PollState }>('poll_vote', {
      messageId,
      options,
    });
    return 'poll' in raw ? raw.poll : raw;
  }

  async attendEvent(
    messageId: string,
    status: AttendanceStatus | 'none',
  ): Promise<AttendanceState> {
    const raw = await invoke<AttendanceState | { attendance: AttendanceState }>(
      'message_attend',
      { messageId, status },
    );
    return 'attendance' in raw ? raw.attendance : raw;
  }

  async markRead(conversationId: string, upTo: string): Promise<void> {
    await invoke<null>('conversation_read', { conversationId, upTo });
  }

  async deleteConversation(conversationId: string): Promise<void> {
    await invoke<null>('conversation_delete', { conversationId });
  }

  async deleteMessage(messageId: string, scope: DeleteScope): Promise<void> {
    await invoke<null>('message_delete', { messageId, scope });
  }

  async editMessage(messageId: string, body: string): Promise<MessageDto> {
    const raw = await invoke<MessageDto | { message: MessageDto }>('message_edit', {
      messageId,
      body,
    });
    return 'message' in raw ? raw.message : raw;
  }

  async pinConversation(
    conversationId: string,
    messageId: string | null,
  ): Promise<MessageDto | null> {
    const raw = await invoke<MessageDto | null | { pinned_message: MessageDto | null }>(
      'conversation_pin',
      { conversationId, messageId },
    );
    if (raw !== null && typeof raw === 'object' && 'pinned_message' in raw) {
      return raw.pinned_message;
    }
    return raw;
  }

  async sendDelivered(ids: string[]): Promise<void> {
    await invoke<null>('stream_delivered', { ids });
  }

  async sendTyping(conversationId: string): Promise<void> {
    await invoke<null>('stream_typing', { conversationId });
  }

  async uploadAvatar(bytes: Uint8Array, contentType: string): Promise<string | null> {
    let binary = '';
    const chunk = 0x8000;
    for (let offset = 0; offset < bytes.length; offset += chunk) {
      binary += String.fromCharCode(...bytes.subarray(offset, offset + chunk));
    }
    const raw = await invoke<{ avatar_url?: string | null } | string | null>('avatar_upload', {
      base64: btoa(binary),
      contentType,
    });

    if (typeof raw === 'string') return raw;
    if (raw && typeof raw === 'object' && 'avatar_url' in raw) return raw.avatar_url ?? null;
    return null;
  }

  async uploadAttachment(
    file: File,
    onProgress?: UploadProgressHandler,
    meta?: { durationMs?: number; waveform?: number[] },
  ): Promise<AttachmentDto> {
    let uploadId: string | null = null;
    const stop = onProgress
      ? subscribe<{ uploadId?: string; sent?: number; total?: number }>(
          'upload:progress',
          (payload) => {
            if (typeof payload.uploadId !== 'string') return;
            if (uploadId === null) {
              if (payload.total !== file.size) return;
              uploadId = payload.uploadId;
            }
            if (payload.uploadId !== uploadId) return;
            onProgress(payload.sent ?? 0, payload.total ?? file.size);
          },
        )
      : () => {};

    try {
      const mime = file.type || 'application/octet-stream';
      const path = (file as File & { path?: string }).path;

      if (typeof path === 'string' && path.length > 0) {
        const raw = await invoke<AttachmentDto>('attachment_upload', {
          path,
          name: file.name,
          mime,
          durationMs: meta?.durationMs,
          waveform: meta?.waveform,
        });
        return withSha(raw);
      }

      const bytes = new Uint8Array(await file.arrayBuffer());
      const raw = await invoke<AttachmentDto>('attachment_upload_bytes', {
        name: file.name,
        mime,
        base64: toBase64(bytes),
        durationMs: meta?.durationMs,
        waveform: meta?.waveform,
      });
      return withSha(raw);
    } finally {
      stop();
    }
  }

  async attachmentPath(sha: string): Promise<string | null> {
    return invoke<string | null>('attachment_path', { sha });
  }

  attachmentDownload(sha: string): Promise<string> {
    return invoke<string>('attachment_download', { sha });
  }

  async attachmentOpen(sha: string): Promise<void> {
    await invoke<null>('attachment_open', { sha });
  }

  async attachmentSave(sha: string, name: string): Promise<string | null> {
    return invoke<string | null>('attachment_save_dialog', { sha, name });
  }

  async blobUrl(sha: string): Promise<string> {
    const path = await invoke<string>('attachment_download', { sha });
    return convertFileSrc(path);
  }

  async thumbUrl(sha: string): Promise<string | null> {
    try {
      const path = await invoke<string>('attachment_thumb', { sha });
      return convertFileSrc(path);
    } catch {
      return this.blobUrl(sha);
    }
  }

  async gifsSearch(query: string, limit = 24): Promise<GifDto[]> {
    const raw = await invoke<GifDto[] | ItemsResponse<GifDto>>('gifs_search', {
      query,
      limit,
    });
    return itemsOf(raw);
  }

  async gifToAttachment(id: string): Promise<AttachmentDto> {
    const raw = await invoke<AttachmentDto | { attachment: AttachmentDto }>(
      'gif_attachment',
      { id },
    );
    return withSha(unwrap<AttachmentDto>(raw, 'attachment'));
  }

  gifPreview(id: string): Promise<string> {
    return cachedGifPreview(id, () => invoke<string>('gif_preview', { id }));
  }

  async stickerPacks(): Promise<StickerPack[]> {
    const raw = await invoke<StickerPackDto[] | ItemsResponse<StickerPackDto>>(
      'sticker_packs',
    );
    return itemsOf(raw).map(toStickerPack);
  }

  async createStickerPack(title: string): Promise<StickerPack> {
    const raw = await invoke<StickerPackDto | { pack: StickerPackDto }>(
      'sticker_pack_create',
      { title },
    );
    return toStickerPack(unwrap<StickerPackDto>(raw, 'pack'));
  }

  async updateStickerPack(
    id: string,
    patch: { title?: string; hidden?: boolean },
  ): Promise<StickerPack> {
    const raw = await invoke<StickerPackDto | { pack: StickerPackDto }>(
      'sticker_pack_update',
      { packId: id, title: patch.title, hidden: patch.hidden },
    );
    return toStickerPack(unwrap<StickerPackDto>(raw, 'pack'));
  }

  async deleteStickerPack(id: string): Promise<void> {
    await invoke<null>('sticker_pack_delete', { packId: id });
  }

  async addSticker(packId: string, blobSha: string): Promise<Sticker> {
    const raw = await invoke<StickerDto | { sticker: StickerDto }>('sticker_add', {
      packId,
      blobSha,
    });
    return toSticker(unwrap<StickerDto>(raw, 'sticker'));
  }

  async deleteSticker(id: string): Promise<void> {
    await invoke<null>('sticker_delete', { stickerId: id });
  }

  async sendSticker(
    conversationId: string,
    stickerId: string,
    clientId?: string,
  ): Promise<MessageDto[]> {
    return this.sendMessage(
      conversationId,
      '',
      [],
      null,
      [],
      clientId,
      'sticker' as unknown as ObjectKind,
      { sticker_id: stickerId } as unknown as ObjectPayload,
    );
  }

  async openUrl(url: string): Promise<void> {
    await invoke<void>('open_url', { url });
  }

  async linkPreview(url: string): Promise<LinkPreview | null> {
    const raw = await invoke<LinkPreview | { preview: LinkPreview | null } | null>(
      'link_preview',
      { url },
    );
    if (!raw) return null;
    return unwrap<LinkPreview | null>(raw, 'preview') ?? null;
  }

  async searchUsers(query: string): Promise<UserDto[]> {
    const raw = await invoke<ItemsResponse<UserDto> | UserDto[]>('users_search', {
      query,
    });
    return itemsOf(raw);
  }

  createContactCode(): Promise<ContactCode> {
    return invoke<ContactCode>('contact_code_create');
  }

  async resolveContactCode(code: string): Promise<UserDto> {
    const raw = await invoke<UserDto | { user: UserDto }>('contact_code_resolve', {
      code,
    });
    return unwrap<UserDto>(raw, 'user');
  }

  async createInvite(): Promise<CreatedInvite> {
    const raw = await invoke<CreatedInvite | { invite: CreatedInvite }>('invite_create');
    return unwrap<CreatedInvite>(raw, 'invite');
  }

  inviteInfo(code: string): Promise<InviteInfo> {
    return invoke<InviteInfo>('invite_info', { code });
  }

  async acceptInvite(code: string): Promise<string> {
    const raw = await invoke<string | { conversation_id: string }>('invite_accept', { code });
    return typeof raw === 'string' ? raw : raw.conversation_id;
  }

  async createGroupInvite(conversationId: string): Promise<CreatedInvite> {
    const raw = await invoke<CreatedInvite | { invite: CreatedInvite }>('group_invite_create', {
      conversationId,
    });
    return unwrap<CreatedInvite>(raw, 'invite');
  }

  adminUsers(query: string, before: string | null, limit: number): Promise<AdminUsersResponse> {
    return invoke<AdminUsersResponse>('admin_users', { query, before, limit });
  }

  async adminUserDisable(
    userId: string,
    disabled: boolean,
    confirmPassword: string,
  ): Promise<void> {
    await invoke<null>('admin_user_disable', { userId, disabled, confirmPassword });
  }

  adminUserResetPassword(userId: string, confirmPassword: string): Promise<ResetToken> {
    return invoke<ResetToken>('admin_user_reset_password', { userId, confirmPassword });
  }

  async adminUserDelete(
    userId: string,
    confirmEmail: string,
    confirmPassword: string,
  ): Promise<void> {
    await invoke<null>('admin_user_delete', { userId, confirmEmail, confirmPassword });
  }

  adminSessions(): Promise<AdminSessionsResponse> {
    return invoke<AdminSessionsResponse>('admin_sessions');
  }

  async adminSessionRevoke(sessionId: string, confirmPassword: string): Promise<void> {
    await invoke<null>('admin_session_revoke', { sessionId, confirmPassword });
  }

  async adminUserConversations(userId: string): Promise<ConversationDto[]> {
    const raw = await invoke<ItemsResponse<ConversationDto> | ConversationDto[]>(
      'admin_user_conversations',
      { userId },
    );
    return itemsOf(raw);
  }

  async adminConversationMessages(
    conversationId: string,
    before?: string,
    limit?: number,
  ): Promise<MessagePage> {
    const raw = await invoke<MessagePage>('admin_conversation_messages', {
      conversationId,
      before: before ?? null,
      limit: limit ?? 50,
    });

    return {
      items: itemsOf(raw?.items),
      has_more: raw?.has_more === true,
    };
  }

  adminInvites(): Promise<AdminInvitesResponse> {
    return invoke<AdminInvitesResponse>('admin_invites');
  }

  adminInviteCreate(confirmPassword: string): Promise<AdminInvite> {
    return invoke<AdminInvite>('admin_invite_create', { confirmPassword });
  }

  adminStats(): Promise<AdminStats> {
    return invoke<AdminStats>('admin_stats');
  }

  adminMetrics(minutes?: number): Promise<AdminMetricsResponse> {
    return invoke<AdminMetricsResponse>('admin_metrics', { minutes });
  }

  adminAudit(before: string | null, limit: number): Promise<AdminAuditResponse> {
    return invoke<AdminAuditResponse>('admin_audit', { before, limit });
  }

  adminBlobs(before: string | null, limit: number): Promise<AdminBlobsResponse> {
    return invoke<AdminBlobsResponse>('admin_blobs', { before, limit });
  }

  async adminBlobDelete(sha: string, confirmPassword: string): Promise<void> {
    await invoke<null>('admin_blob_delete', { sha, confirmPassword });
  }

  adminUploads(): Promise<AdminUploadsResponse> {
    return invoke<AdminUploadsResponse>('admin_uploads');
  }

  async adminUploadCancel(id: string, confirmPassword: string): Promise<void> {
    await invoke<null>('admin_upload_cancel', { id, confirmPassword });
  }

  async streamStart(): Promise<ConnectionState> {
    const raw = await invoke<{ state?: ConnectionState } | ConnectionState>('stream_start');
    const value = typeof raw === 'string' ? raw : raw?.state;
    return CONNECTION_STATES.includes(value as ConnectionState)
      ? (value as ConnectionState)
      : 'connecting';
  }

  async streamStop(): Promise<void> {
    await invoke<null>('stream_stop');
  }

  onEvent(handler: (event: StreamEvent) => void): () => void {
    const stopStream = subscribe<unknown>('stream:event', (payload) => {
      const event = parsePayload<StreamEvent>(payload);
      if (event && typeof event.t === 'string') handler(event);
    });

    const stopUpload = subscribe<{ uploadId?: string; sent?: number; total?: number }>(
      'upload:progress',
      (payload) => {
        if (typeof payload.uploadId !== 'string') return;
        handler({
          t: 'upload:progress',
          uploadId: payload.uploadId,
          sent: payload.sent ?? 0,
          total: payload.total ?? 0,
        } as unknown as StreamEvent);
      },
    );

    const stopDownload = subscribe<{ sha?: string; received?: number; total?: number }>(
      'download:progress',
      (payload) => {
        if (typeof payload.sha !== 'string') return;
        handler({
          t: 'download:progress',
          sha: payload.sha,
          received: payload.received ?? 0,
          total: payload.total ?? 0,
        } as unknown as StreamEvent);
      },
    );

    return () => {
      stopStream();
      stopUpload();
      stopDownload();
    };
  }

  onState(handler: (state: ConnectionState) => void): () => void {
    return subscribe<unknown>('stream:state', (payload) => {
      const state = stateOf(payload);
      if (state) handler(state);
    });
  }
}

export const transport: Transport = hasTauriBridge()
  ? new TauriTransport()
  : new WebTransport();
