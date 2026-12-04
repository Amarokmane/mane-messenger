import type {
  Appearance,
  AppearanceEnvelope,
  BackgroundPreset,
  ConnectionState,
  ContactCode,
  ConversationDto,
  GifDto,
  GroupMemberDto,
  LinkPreviewDto,
  MessageDto,
  MessagePage,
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
  AdminUpload,
  AdminUploadsResponse,
  AdminUsersResponse,
  ResetToken,
} from './admin/types';
import { IpcError } from './ipc';
import type { DeviceInfo } from './device';
import type {
  AttachmentDto,
  AuthRegisterInput,
  PageOptions,
  ProfileUpdate,
  Transport,
  UploadProgressHandler,
} from './transport';
import type {
  AttendanceState,
  AttendanceStatus,
  AuthConfig,
  AuthSession,
  CreatedInvite,
  InviteConversation,
  InviteInfo,
  ObjectKind,
  ObjectPayload,
  PollState,
  SearchHit,
  SearchOptions,
  SearchResults,
  SettingsView,
  Sticker,
  StickerPack,
  User,
} from './types';

/**
 * Браузерный транспорт: тот же origin, cookie-сессия, HTTP + WebSocket.
 * UI не знает, где он работает: методы и события совпадают с TauriTransport.
 */

interface ServerPeer {
  id: string;
  email?: string;
  display_name?: string;
  username?: string | null;
  avatar_url?: string | null;
  online?: boolean;
  role?: 'admin' | 'user';
  disabled?: boolean;
  deleted_at?: number | null;
  created_at?: number;
  last_seen?: number | null;
}

interface ServerConversation {
  id: string;
  kind?: string;
  peer?: ServerPeer | null;
  title?: string | null;
  avatar_url?: string | null;
  role?: string;
  members_count?: number;
  last_message?: MessageDto | null;
  pinned_message_id?: string | null;
  pinned_message?: MessageDto | null;
  unread?: number;
  muted?: boolean;
  saved?: boolean;
  updated_at: number;
}

/** Публичная карточка группы в `GET /invites/{code}`: сервер отдаёт snake_case. */
interface ServerInviteConversation {
  id: string;
  title?: string | null;
  members_count?: number;
  avatar_url?: string | null;
}

interface ServerAuditEntry {
  id: number | string;
  at: number;
  actor_id: string | null;
  action: string;
  result: 'ok' | 'denied' | 'failed';
  target: string | null;
  ip: string | null;
}

type Query = Record<string, string | number | null | undefined>;

interface RequestOptions {
  body?: unknown;
  query?: Query;
  confirmPassword?: string;
  /** Переопределяет таймаут запроса, мс: загрузка/скачивание файлов — дольше. */
  timeoutMs?: number;
}

const CROCKFORD = '0123456789ABCDEFGHJKMNPQRSTVWXYZ';
const PING_MS = 25_000;
const DEAD_MS = 60_000;
const MAX_BACKOFF_SEC = 30;
/** Обычный запрос не должен висеть дольше 20 с: иначе UI «зависает» без ошибки. */
const REQUEST_TIMEOUT_MS = 20_000;
/** Загрузка/докачка файла может идти долго, но не бесконечно. */
const FILE_TIMEOUT_MS = 120_000;

/**
 * `fetch` с таймаутом и понятной сетевой ошибкой. Код `local.network`
 * сохранён: его уже понимают `toAppError` и баннер соединения.
 */
async function fetchWithTimeout(
  input: RequestInfo | URL,
  init: RequestInit,
  timeoutMs: number,
): Promise<Response> {
  const controller = new AbortController();
  const timer = window.setTimeout(() => controller.abort(), timeoutMs);

  try {
    return await fetch(input, { ...init, signal: controller.signal });
  } catch {
    if (controller.signal.aborted) {
      throw new IpcError('local.network', 'Превышено время ожидания ответа сервера');
    }
    throw new IpcError('local.network', 'Нет связи с сервером');
  } finally {
    window.clearTimeout(timer);
  }
}

function isUlid(value: string): boolean {
  return /^[0-9A-HJKMNP-TV-Z]{26}$/i.test(value);
}

/** ULID для `client_id`: 10 символов времени + 16 случайных, Crockford base32. */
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

function toUserDto(raw: ServerPeer): UserDto {
  return {
    id: raw.id,
    email: raw.email ?? '',
    display_name: raw.display_name ?? '',
    username: raw.username ?? null,
    avatar_url: raw.avatar_url ?? null,
    role: raw.role ?? 'user',
    disabled: raw.disabled ?? false,
    deleted_at: raw.deleted_at ?? null,
    created_at: raw.created_at ?? 0,
    last_seen: raw.last_seen ?? null,
  };
}

function toConversationDto(raw: ServerConversation): ConversationDto {
  const kind = raw.kind === 'group' ? 'group' : 'direct';
  const role =
    raw.role === 'owner' || raw.role === 'admin' || raw.role === 'member'
      ? raw.role
      : 'member';

  return {
    id: raw.id,
    kind,
    peer: raw.peer ? toUserDto(raw.peer) : null,
    title: raw.title ?? null,
    avatar_url: raw.avatar_url ?? null,
    role,
    members_count: raw.members_count ?? (kind === 'direct' ? 2 : 0),
    last_message: raw.last_message ?? null,
    pinned_message_id: raw.pinned_message_id ?? null,
    ...(raw.pinned_message !== undefined ? { pinned_message: raw.pinned_message } : {}),
    unread: raw.unread ?? 0,
    muted: raw.muted === true,
    saved: raw.saved === true,
    updated_at: raw.updated_at,
  };
}

function toInviteConversation(raw: ServerInviteConversation): InviteConversation {
  return {
    id: raw.id,
    title: raw.title ?? null,
    membersCount: raw.members_count ?? 0,
    avatarUrl: raw.avatar_url ?? null,
  };
}

function itemsOf<T>(raw: { items?: T[] } | T[] | null | undefined): T[] {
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
  raw: MessageDto | { message?: MessageDto | null; messages?: MessageDto[] },
): MessageDto[] {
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

/**
 * `kind` для отправки: `image`, если все mime `image/*`; `video`, если все `video/*`;
 * `file` — остальное. Mime неизвестен — `text`: сервер вычислит сам по вложениям.
 */
function attachmentKind(mimes: Array<string | undefined>): string {
  if (mimes.length === 0) return 'text';
  if (mimes.some((mime) => !mime)) return 'text';
  if (mimes.every((mime) => mime!.startsWith('image/'))) return 'image';
  if (mimes.every((mime) => mime!.startsWith('video/'))) return 'video';
  if (mimes.every((mime) => mime!.startsWith('audio/'))) return 'audio';
  return 'file';
}

function withQuery(path: string, query: Query | undefined): string {
  if (!query) return path;

  const params = new URLSearchParams();
  for (const [key, value] of Object.entries(query)) {
    if (value === null || value === undefined || value === '') continue;
    params.set(key, String(value));
  }

  const search = params.toString();
  return search ? `${path}?${search}` : path;
}

async function safeText(response: Response): Promise<string> {
  try {
    return await response.text();
  } catch {
    return '';
  }
}

const FALLBACK_CHUNK = 4 * 1024 * 1024;

/** Превью GIF в памяти: один id — один object URL за сессию. */
const gifPreviewCache = new Map<string, Promise<string>>();

/** Сервер отдаёт `blob_sha`; UI адресует файл по `sha`. */
function withSha(raw: AttachmentDto): AttachmentDto {
  return { ...raw, sha: raw.sha ?? raw.blob_sha };
}

/** M24: DTO стикера → camelCase для UI. */
function toSticker(raw: StickerDto): Sticker {
  return {
    id: raw.id,
    blobSha: raw.blob_sha,
    url: raw.url,
    createdAt: raw.created_at,
  };
}

function toStickerPack(raw: StickerPackDto): StickerPack {
  return {
    id: raw.id,
    title: raw.title,
    hidden: raw.hidden,
    stickers: (raw.stickers ?? []).map(toSticker),
  };
}

function toIpcError(status: number, text: string): IpcError {
  if (text) {
    try {
      let value: unknown = JSON.parse(text);

      if (value && typeof value === 'object' && 'error' in value) {
        value = (value as { error: unknown }).error;
      }

      if (value && typeof value === 'object') {
        const body = value as { code?: unknown; message?: unknown; request_id?: unknown };
        if (typeof body.code === 'string' && typeof body.message === 'string') {
          return new IpcError(
            body.code,
            body.code === 'forward_denied'
              ? 'Автор сообщения запретил пересылку'
              : body.message,
            typeof body.request_id === 'string' ? body.request_id : null,
          );
        }
      }
    } catch {
      // Не JSON — ниже вернём internal.
    }
  }

  return new IpcError('internal', `HTTP ${status}`);
}

export class WebTransport implements Transport {
  private socket: WebSocket | null = null;
  private started = false;
  private attempt = 0;
  private reconnectTimer: number | null = null;
  private pingTimer: number | null = null;
  private lastActivity = 0;
  private state: ConnectionState = 'disconnected';
  private eventHandlers = new Set<(event: StreamEvent) => void>();
  private stateHandlers = new Set<(state: ConnectionState) => void>();
  /** mime загруженных в этой сессии вложений: id → mime, для выбора `kind`. */
  private attachmentMimes = new Map<string, string>();
  /** Последний id сообщения из потока: уходит в `hello.last_seen_id` после реконнекта. */
  private lastSeenId: string | null = null;

  // ── HTTP ────────────────────────────────────────────────────────────────

  private async request<T>(
    method: 'GET' | 'POST' | 'PATCH' | 'PUT' | 'DELETE',
    path: string,
    options: RequestOptions = {},
  ): Promise<T> {
    const headers: Record<string, string> = {};

    if (method === 'POST' || method === 'PATCH' || method === 'PUT' || method === 'DELETE') {
      headers['X-Requested-With'] = 'mm';
    }
    if (options.body !== undefined) {
      headers['Content-Type'] = 'application/json';
    }
    if (options.confirmPassword !== undefined) {
      headers['X-Confirm-Password'] = options.confirmPassword;
    }

    const response = await fetchWithTimeout(
      withQuery(path, options.query),
      {
        method,
        credentials: 'include',
        headers,
        body: options.body === undefined ? undefined : JSON.stringify(options.body),
      },
      options.timeoutMs ?? REQUEST_TIMEOUT_MS,
    );

    if (!response.ok) {
      throw toIpcError(response.status, await safeText(response));
    }

    if (response.status === 204) return undefined as T;

    const text = await safeText(response);
    if (!text) return undefined as T;

    try {
      return JSON.parse(text) as T;
    } catch {
      throw new IpcError('internal', 'Некорректный ответ сервера');
    }
  }

  // ── auth ────────────────────────────────────────────────────────────────

  authConfig(): Promise<AuthConfig> {
    return this.request<AuthConfig>('GET', '/api/v1/auth/config');
  }

  async authLogin(email: string, password: string, device?: DeviceInfo): Promise<User> {
    const body: Record<string, unknown> = { email: email.trim(), password };
    if (device) {
      body.device_id = device.id;
      body.device_name = device.name;
    }

    const raw = await this.request<User | { user: User }>('POST', '/api/v1/auth/login', {
      body,
    });
    return unwrap<User>(raw, 'user');
  }

  async authRegister(input: AuthRegisterInput, device?: DeviceInfo): Promise<User> {
    const body: Record<string, unknown> = {
      email: input.email.trim(),
      password: input.password,
      display_name: input.displayName.trim(),
    };

    const code = input.code?.trim();
    if (code) body.code = code;

    if (device) {
      body.device_id = device.id;
      body.device_name = device.name;
    }

    const raw = await this.request<User | { user: User }>('POST', '/api/v1/auth/register', {
      body,
    });
    const registered = unwrap<User>(raw, 'user');

    // Контракт не выдаёт cookie на регистрации — входим тем же паролем.
    await this.authLogin(input.email, input.password, device);
    return registered;
  }

  async resetPassword(email: string, token: string, newPassword: string): Promise<void> {
    await this.request<void>('POST', '/api/v1/auth/reset-password', {
      body: { email: email.trim(), token: token.trim(), new_password: newPassword },
    });
  }

  async authMe(): Promise<User> {
    const raw = await this.request<User | { user: User }>('GET', '/api/v1/me');
    return unwrap<User>(raw, 'user');
  }

  async updateMe(input: ProfileUpdate): Promise<User> {
    const body: Record<string, unknown> = {};

    if (input.displayName !== undefined) body.display_name = input.displayName.trim();
    if (input.username !== undefined) {
      body.username = input.username.trim().replace(/^@/, '').toLowerCase();
    }

    const raw = await this.request<User | { user: User }>('PATCH', '/api/v1/me', { body });
    return unwrap<User>(raw, 'user');
  }

  async authRestore(): Promise<User | null> {
    try {
      return await this.authMe();
    } catch (error) {
      if (error instanceof IpcError && error.code === 'unauthenticated') return null;
      throw error;
    }
  }

  async authLogout(): Promise<void> {
    try {
      await this.request<void>('POST', '/api/v1/auth/logout');
    } catch (error) {
      if (!(error instanceof IpcError && error.code === 'unauthenticated')) throw error;
    }
  }

  async authSessions(): Promise<AuthSession[]> {
    const raw = await this.request<{ items?: AuthSession[] }>('GET', '/api/v1/auth/sessions');
    return Array.isArray(raw?.items) ? raw.items : [];
  }

  async authSessionRevoke(sessionId: string): Promise<void> {
    await this.request<void>('DELETE', `/api/v1/auth/sessions/${encodeURIComponent(sessionId)}`);
  }

  async authPasswordChange(currentPassword: string, newPassword: string): Promise<void> {
    await this.request<void>('POST', '/api/v1/auth/password', {
      body: { current_password: currentPassword, new_password: newPassword },
    });
  }

  // ── settings ────────────────────────────────────────────────────────────

  settingsGet(): Promise<SettingsView> {
    return Promise.resolve({ server_url: window.location.origin, connected: true });
  }

  settingsSetServerUrl(): Promise<SettingsView> {
    return Promise.resolve({ server_url: window.location.origin, connected: true });
  }

  // ── privacy ─────────────────────────────────────────────────────────────

  getPrivacy(): Promise<PrivacyView> {
    return this.request<PrivacyView>('GET', '/api/v1/me/privacy');
  }

  async updatePrivacy(rules: Partial<PrivacyRules>): Promise<PrivacyRules> {
    const raw = await this.request<{ rules: PrivacyRules }>('PATCH', '/api/v1/me/privacy', {
      body: { rules },
    });
    return raw.rules;
  }

  async setPrivacyException(
    subjectId: string,
    rule: PrivacyRuleName,
    effect: PrivacyEffect,
  ): Promise<PrivacyException> {
    const raw = await this.request<{ exception: PrivacyException }>(
      'PUT',
      `/api/v1/me/privacy/exceptions/${encodeURIComponent(subjectId)}`,
      { body: { rule, effect } },
    );
    return raw.exception;
  }

  async deletePrivacyException(subjectId: string, rule: PrivacyRuleName): Promise<void> {
    await this.request<void>(
      'DELETE',
      `/api/v1/me/privacy/exceptions/${encodeURIComponent(subjectId)}/${encodeURIComponent(rule)}`,
    );
  }

  // ── appearance ──────────────────────────────────────────────────────────

  appearanceGet(): Promise<AppearanceEnvelope> {
    return this.request<AppearanceEnvelope>('GET', '/api/v1/me/appearance');
  }

  appearancePut(appearance: Appearance): Promise<AppearanceEnvelope> {
    return this.request<AppearanceEnvelope>('PUT', '/api/v1/me/appearance', {
      body: { appearance },
    });
  }

  async backgroundsList(): Promise<BackgroundPreset[]> {
    const raw = await this.request<{ items?: BackgroundPreset[] } | BackgroundPreset[]>(
      'GET',
      '/api/v1/appearance/backgrounds',
    );
    return itemsOf(raw);
  }

  backgroundUrl(id: string): Promise<string> {
    return Promise.resolve(
      new URL(`/api/v1/appearance/backgrounds/${encodeURIComponent(id)}`, window.location.origin)
        .toString(),
    );
  }

  // ── push ────────────────────────────────────────────────────────────────

  pushConfig(): Promise<PushConfig> {
    return this.request<PushConfig>('GET', '/api/v1/push/config');
  }

  async pushSubscribe(subscription: PushSubscriptionInput): Promise<void> {
    await this.request<void>('POST', '/api/v1/push/subscribe', { body: subscription });
  }

  async pushUnsubscribe(endpoint: string): Promise<void> {
    await this.request<void>('POST', '/api/v1/push/unsubscribe', { body: { endpoint } });
  }

  async pushTest(): Promise<void> {
    await this.request<void>('POST', '/api/v1/push/test');
  }

  // ── chat ────────────────────────────────────────────────────────────────

  async listConversations(): Promise<ConversationDto[]> {
    const raw = await this.request<{ items?: ServerConversation[] } | ServerConversation[]>(
      'GET',
      '/api/v1/conversations',
    );
    return itemsOf(raw).map(toConversationDto);
  }

  async openConversation(peer: string): Promise<ConversationDto> {
    const value = (peer ?? '').trim();
    if (!value) throw new IpcError('validation_failed', 'Укажите собеседника');

    let body: Record<string, string>;

    if (value.startsWith('@')) {
      const user = await this.resolveUsername(value);
      body = { peer_id: user.id };
    } else if (isUlid(value)) {
      body = { peer_id: value };
    } else if (value.includes('@')) {
      body = { peer_email: value };
    } else {
      const user = await this.resolveUsername(`@${value}`);
      body = { peer_id: user.id };
    }

    const raw = await this.request<
      { conversation: ServerConversation } | ServerConversation
    >('POST', '/api/v1/conversations', { body });

    return toConversationDto(unwrap<ServerConversation>(raw, 'conversation'));
  }

  /** M18: личная беседа «Избранное» (idempotent `POST /conversations/self`). */
  async openSaved(): Promise<ConversationDto> {
    const raw = await this.request<
      { conversation: ServerConversation } | ServerConversation
    >('POST', '/api/v1/conversations/self');
    return toConversationDto(unwrap<ServerConversation>(raw, 'conversation'));
  }

  async getConversation(conversationId: string): Promise<ConversationDto> {
    const raw = await this.request<{ conversation: ServerConversation } | ServerConversation>(
      'GET',
      `/api/v1/conversations/${encodeURIComponent(conversationId)}`,
    );
    return toConversationDto(unwrap<ServerConversation>(raw, 'conversation'));
  }

  async createGroup(title: string, memberIds: string[]): Promise<ConversationDto> {
    const raw = await this.request<
      { conversation: ServerConversation } | ServerConversation
    >('POST', '/api/v1/groups', { body: { title, member_ids: memberIds } });

    return toConversationDto(unwrap<ServerConversation>(raw, 'conversation'));
  }

  async groupMembers(conversationId: string): Promise<GroupMemberDto[]> {
    const raw = await this.request<{ items?: GroupMemberDto[] } | GroupMemberDto[]>(
      'GET',
      `/api/v1/conversations/${encodeURIComponent(conversationId)}/members`,
    );
    return itemsOf(raw).map((member) => ({
      user: member.user,
      role:
        member.role === 'owner' || member.role === 'admin' ? member.role : 'member',
    }));
  }

  async addGroupMember(
    conversationId: string,
    userId: string,
  ): Promise<GroupMemberDto> {
    const raw = await this.request<GroupMemberDto | { member: GroupMemberDto }>(
      'POST',
      `/api/v1/conversations/${encodeURIComponent(conversationId)}/members`,
      { body: { user_id: userId } },
    );

    return unwrap<GroupMemberDto>(raw, 'member');
  }

  async removeGroupMember(conversationId: string, userId: string): Promise<void> {
    await this.request<void>(
      'DELETE',
      `/api/v1/conversations/${encodeURIComponent(conversationId)}/members/${encodeURIComponent(userId)}`,
    );
  }

  async renameGroup(conversationId: string, title: string): Promise<void> {
    await this.request<void>(
      'PATCH',
      `/api/v1/conversations/${encodeURIComponent(conversationId)}`,
      { body: { title } },
    );
  }

  async setConversationMute(
    conversationId: string,
    muted: boolean,
  ): Promise<ConversationDto> {
    await this.request<void>(
      'PATCH',
      `/api/v1/conversations/${encodeURIComponent(conversationId)}/mute`,
      { body: { muted } },
    );
    return this.getConversation(conversationId);
  }

  async uploadGroupAvatar(
    conversationId: string,
    bytes: Uint8Array,
    contentType: string,
  ): Promise<ConversationDto> {
    const response = await fetchWithTimeout(
      `/api/v1/conversations/${encodeURIComponent(conversationId)}/avatar`,
      {
        method: 'PUT',
        credentials: 'include',
        headers: {
          'X-Requested-With': 'mm',
          'Content-Type': contentType,
        },
        body: bytes as unknown as BodyInit,
      },
      FILE_TIMEOUT_MS,
    );

    if (!response.ok) {
      throw toIpcError(response.status, await safeText(response));
    }

    const raw = JSON.parse(await safeText(response)) as {
      conversation?: ServerConversation;
    };
    if (!raw.conversation) throw toIpcError(500, 'Некорректный ответ сервера');
    return toConversationDto(raw.conversation);
  }

  async deleteGroupAvatar(conversationId: string): Promise<void> {
    await this.request<void>(
      'DELETE',
      `/api/v1/conversations/${encodeURIComponent(conversationId)}/avatar`,
    );
  }

  async pageMessages(
    conversationId: string,
    options: PageOptions = {},
  ): Promise<MessagePage> {
    const raw = await this.request<{ items?: MessageDto[]; has_more?: boolean }>(
      'GET',
      `/api/v1/conversations/${encodeURIComponent(conversationId)}/messages`,
      {
        query: {
          before: options.before,
          after: options.after,
          limit: options.limit ?? 50,
        },
      },
    );

    return {
      items: Array.isArray(raw?.items) ? raw.items : [],
      has_more: raw?.has_more === true,
    };
  }

  async searchMessages(
    query: string,
    options: SearchOptions = {},
  ): Promise<SearchResults> {
    interface ServerHit {
      id: string;
      conversation_id: string;
      sent_at: number;
      sender_id: string;
      sender_name: string;
      snippet: string;
    }

    const raw = await this.request<{ items?: ServerHit[]; has_more?: boolean }>(
      'GET',
      '/api/v1/messages/search',
      {
        query: {
          q: query,
          conversation_id: options.conversationId,
          before: options.before,
          limit: Math.min(Math.max(options.limit ?? 20, 1), 50),
        },
      },
    );

    const items: SearchHit[] = (Array.isArray(raw?.items) ? raw.items : []).map(
      (hit) => ({
        id: hit.id,
        conversationId: hit.conversation_id,
        sentAt: hit.sent_at,
        senderId: hit.sender_id,
        senderName: hit.sender_name,
        snippet: hit.snippet,
      }),
    );

    return { items, hasMore: raw?.has_more === true };
  }

  async sendMessage(
    conversationId: string,
    body: string,
    attachmentIds: string[] = [],
    replyToId?: string | null,
    forwardIds: string[] = [],
    clientId?: string,
    objectKind?: ObjectKind,
    payload?: ObjectPayload | null,
  ): Promise<MessageDto[]> {
    // Объект M9: `kind` задаёт вызывающий, payload уходит отдельным полем.
    const kind =
      objectKind ??
      attachmentKind(attachmentIds.map((id) => this.attachmentMimes.get(id)));
    const raw = await this.request<MessageDto | { message?: MessageDto; messages?: MessageDto[] }>(
      'POST',
      `/api/v1/conversations/${encodeURIComponent(conversationId)}/messages`,
      {
        body: {
          client_id: clientId ?? newClientId(),
          body,
          kind,
          payload: objectKind ? (payload ?? null) : undefined,
          attachment_ids: attachmentIds,
          reply_to_id: replyToId ?? null,
          forward_ids: forwardIds,
        },
      },
    );
    return unwrapMessages(raw);
  }

  async votePoll(messageId: string, options: number[]): Promise<PollState> {
    const raw = await this.request<{ poll: PollState }>(
      'POST',
      `/api/v1/messages/${encodeURIComponent(messageId)}/vote`,
      { body: { options } },
    );
    return raw.poll;
  }

  async attendEvent(
    messageId: string,
    status: AttendanceStatus | 'none',
  ): Promise<AttendanceState> {
    const raw = await this.request<{ attendance: AttendanceState }>(
      'POST',
      `/api/v1/messages/${encodeURIComponent(messageId)}/attend`,
      { body: { status } },
    );
    return raw.attendance;
  }

  async markRead(conversationId: string, upTo: string): Promise<void> {
    await this.request<void>(
      'POST',
      `/api/v1/conversations/${encodeURIComponent(conversationId)}/read`,
      { body: { up_to: upTo } },
    );
  }

  async deleteMessage(messageId: string, scope: 'me' | 'all'): Promise<void> {
    await this.request<void>('DELETE', `/api/v1/messages/${encodeURIComponent(messageId)}`, {
      body: { scope },
    });
  }

  async editMessage(messageId: string, body: string): Promise<MessageDto> {
    const raw = await this.request<{ message: MessageDto } | MessageDto>(
      'PATCH',
      `/api/v1/messages/${encodeURIComponent(messageId)}`,
      { body: { body } },
    );
    return unwrap<MessageDto>(raw, 'message');
  }

  async pinConversation(
    conversationId: string,
    messageId: string | null,
  ): Promise<MessageDto | null> {
    const raw = await this.request<{ pinned_message?: MessageDto | null }>(
      'PATCH',
      `/api/v1/conversations/${encodeURIComponent(conversationId)}/pin`,
      { body: { message_id: messageId } },
    );
    return raw?.pinned_message ?? null;
  }

  async deleteConversation(conversationId: string): Promise<void> {
    await this.request<void>(
      'DELETE',
      `/api/v1/conversations/${encodeURIComponent(conversationId)}`,
    );
  }

  async sendDelivered(ids: string[]): Promise<void> {
    if (ids.length === 0) return;
    this.send({ t: 'delivered', ids });
  }

  async sendTyping(conversationId: string): Promise<void> {
    this.send({ t: 'typing', conversation_id: conversationId });
  }

  async uploadAvatar(bytes: Uint8Array, contentType: string): Promise<string | null> {
    const response = await fetchWithTimeout(
      '/api/v1/me/avatar',
      {
        method: 'POST',
        credentials: 'include',
        headers: {
          'X-Requested-With': 'mm',
          'Content-Type': contentType,
        },
        body: bytes as unknown as BodyInit,
      },
      FILE_TIMEOUT_MS,
    );

    if (!response.ok) {
      throw toIpcError(response.status, await safeText(response));
    }

    const text = await safeText(response);
    if (!text) return '/api/v1/me/avatar';

    try {
      const raw = JSON.parse(text) as
        | string
        | { avatar_url?: string | null; user?: { avatar_url?: string | null } };

      if (typeof raw === 'string') return raw;
      if (typeof raw.avatar_url === 'string') return raw.avatar_url;
      if (typeof raw.user?.avatar_url === 'string') return raw.user.avatar_url;
      return '/api/v1/me/avatar';
    } catch {
      return '/api/v1/me/avatar';
    }
  }

  async uploadAttachment(
    file: File,
    onProgress?: UploadProgressHandler,
    meta?: { durationMs?: number; waveform?: number[] },
  ): Promise<AttachmentDto> {
    const mime = file.type || 'application/octet-stream';
    const begin = await this.request<{ upload_id: string; chunk_size?: number }>(
      'POST',
      '/api/v1/uploads',
      { body: { size: file.size, mime, name: file.name }, timeoutMs: FILE_TIMEOUT_MS },
    );

    const chunkSize =
      typeof begin.chunk_size === 'number' && begin.chunk_size > 0
        ? begin.chunk_size
        : FALLBACK_CHUNK;
    const uploadUrl = `/api/v1/uploads/${encodeURIComponent(begin.upload_id)}`;

    try {
      let sent = 0;
      for (let offset = 0; offset < file.size; offset += chunkSize) {
        const end = Math.min(offset + chunkSize, file.size);
        const response = await fetchWithTimeout(
          `${uploadUrl}/${offset / chunkSize}`,
          {
            method: 'PUT',
            credentials: 'include',
            headers: { 'Content-Type': 'application/octet-stream' },
            body: file.slice(offset, end),
          },
          FILE_TIMEOUT_MS,
        );

        if (!response.ok) {
          throw toIpcError(response.status, await safeText(response));
        }

        sent = end;
        onProgress?.(sent, file.size);
        this.emitLocal({
          t: 'upload:progress',
          uploadId: begin.upload_id,
          sent,
          total: file.size,
        });
      }

      const completeBody =
        meta?.durationMs !== undefined || meta?.waveform !== undefined
          ? {
              duration_ms: meta.durationMs,
              waveform: meta.waveform,
            }
          : undefined;
      const raw = await this.request<{ attachment: AttachmentDto }>(
        'POST',
        `${uploadUrl}/complete`,
        { timeoutMs: FILE_TIMEOUT_MS, body: completeBody },
      );
      const attachment = withSha(unwrap<AttachmentDto>(raw, 'attachment'));
      this.attachmentMimes.set(attachment.id, attachment.mime);
      return attachment;
    } catch (cause) {
      void fetch(uploadUrl, {
        method: 'DELETE',
        credentials: 'include',
        headers: { 'X-Requested-With': 'mm' },
      }).catch(() => {
        // Отмена — best effort: незавершённая загрузка истечёт сама.
      });
      throw cause;
    }
  }

  attachmentPath(): Promise<string | null> {
    return Promise.resolve(null);
  }

  attachmentDownload(sha: string): Promise<unknown> {
    return Promise.resolve(this.blobUrl(sha));
  }

  async attachmentOpen(sha: string): Promise<unknown> {
    window.open(this.blobUrl(sha), '_blank', 'noopener');
    return undefined;
  }

  async attachmentSaveAs(sha: string): Promise<unknown> {
    const link = document.createElement('a');
    link.href = this.blobUrl(sha);
    link.download = sha;
    link.rel = 'noopener';
    link.click();
    return undefined;
  }

  async attachmentSave(sha: string, name: string): Promise<string | null> {
    const link = document.createElement('a');
    link.href = this.blobUrl(sha);
    link.download = name || sha;
    link.rel = 'noopener';
    document.body.appendChild(link);
    link.click();
    link.remove();
    return null;
  }

  blobUrl(sha: string): string {
    return `/api/v1/blobs/${encodeURIComponent(sha)}`;
  }

  thumbUrl(sha: string): string {
    return `/api/v1/thumbs/${encodeURIComponent(sha)}`;
  }

  async gifsSearch(query: string, limit = 24): Promise<GifDto[]> {
    const raw = await this.request<{ items?: GifDto[] } | GifDto[]>(
      'GET',
      '/api/v1/gifs/search',
      { query: { q: query, limit } },
    );
    return itemsOf(raw);
  }

  async gifToAttachment(id: string): Promise<AttachmentDto> {
    const raw = await this.request<AttachmentDto | { attachment?: AttachmentDto }>(
      'POST',
      '/api/v1/gifs',
      { body: { id } },
    );
    const attachment = withSha(unwrap<AttachmentDto>(raw, 'attachment'));
    this.attachmentMimes.set(attachment.id, attachment.mime);
    return attachment;
  }

  gifPreview(id: string): Promise<string> {
    const cached = gifPreviewCache.get(id);
    if (cached) return cached;

    const pending = (async () => {
      let response: Response;

      try {
        response = await fetch(`/api/v1/gifs/${encodeURIComponent(id)}/preview?v=2`, {
          credentials: 'include',
        });
      } catch {
        throw new IpcError('local.network', 'Нет связи с сервером');
      }

      if (!response.ok) {
        throw toIpcError(response.status, await safeText(response));
      }

      const blob = await response.blob();
      return URL.createObjectURL(blob);
    })();

    gifPreviewCache.set(id, pending);
    pending.catch(() => {
      if (gifPreviewCache.get(id) === pending) gifPreviewCache.delete(id);
    });
    return pending;
  }

  async stickerPacks(): Promise<StickerPack[]> {
    const raw = await this.request<{ items?: StickerPackDto[] } | StickerPackDto[]>(
      'GET',
      '/api/v1/sticker-packs',
    );
    return itemsOf(raw).map(toStickerPack);
  }

  async createStickerPack(title: string): Promise<StickerPack> {
    const raw = await this.request<{ pack: StickerPackDto }>(
      'POST',
      '/api/v1/sticker-packs',
      { body: { title } },
    );
    return toStickerPack(raw.pack);
  }

  async updateStickerPack(
    id: string,
    patch: { title?: string; hidden?: boolean },
  ): Promise<StickerPack> {
    const body: { title?: string; hidden?: boolean } = {};
    if (patch.title !== undefined) body.title = patch.title;
    if (patch.hidden !== undefined) body.hidden = patch.hidden;
    const raw = await this.request<{ pack: StickerPackDto }>(
      'PATCH',
      `/api/v1/sticker-packs/${encodeURIComponent(id)}`,
      { body },
    );
    return toStickerPack(raw.pack);
  }

  async deleteStickerPack(id: string): Promise<void> {
    await this.request<void>(
      'DELETE',
      `/api/v1/sticker-packs/${encodeURIComponent(id)}`,
    );
  }

  async addSticker(packId: string, blobSha: string): Promise<Sticker> {
    const raw = await this.request<{ sticker: StickerDto }>(
      'POST',
      `/api/v1/sticker-packs/${encodeURIComponent(packId)}/stickers`,
      { body: { blob_sha: blobSha } },
    );
    return toSticker(raw.sticker);
  }

  async deleteSticker(id: string): Promise<void> {
    await this.request<void>('DELETE', `/api/v1/stickers/${encodeURIComponent(id)}`);
  }

  async sendSticker(
    conversationId: string,
    stickerId: string,
    clientId?: string,
  ): Promise<MessageDto[]> {
    const raw = await this.request<MessageDto | { message?: MessageDto; messages?: MessageDto[] }>(
      'POST',
      `/api/v1/conversations/${encodeURIComponent(conversationId)}/messages`,
      {
        body: {
          client_id: clientId ?? newClientId(),
          body: '',
          kind: 'sticker',
          payload: { sticker_id: stickerId },
          attachment_ids: [],
          reply_to_id: null,
          forward_ids: [],
        },
      },
    );
    return unwrapMessages(raw);
  }

  async openUrl(url: string): Promise<void> {
    window.open(url, '_blank', 'noopener,noreferrer');
  }

  async linkPreview(url: string): Promise<LinkPreviewDto | null> {
    const raw = await this.request<
      LinkPreviewDto | { preview?: LinkPreviewDto | null } | null
    >('GET', '/api/v1/links/preview', { query: { url } });

    if (!raw) return null;
    return unwrap<LinkPreviewDto | null>(raw, 'preview') ?? null;
  }

  async searchUsers(query: string): Promise<UserDto[]> {
    const raw = await this.request<{ items?: ServerPeer[] } | ServerPeer[]>(
      'GET',
      '/api/v1/users/search',
      { query: { q: query } },
    );
    return itemsOf(raw).map(toUserDto);
  }

  createContactCode(): Promise<ContactCode> {
    return this.request<ContactCode>('POST', '/api/v1/contact-codes');
  }

  async resolveContactCode(code: string): Promise<UserDto> {
    const value = code.trim().toUpperCase();
    if (!value) throw new IpcError('validation_failed', 'Введите код');

    const raw = await this.request<ServerPeer | { user: ServerPeer }>(
      'POST',
      `/api/v1/contact-codes/${encodeURIComponent(value)}/resolve`,
    );
    return toUserDto(unwrap<ServerPeer>(raw, 'user'));
  }

  async createInvite(): Promise<CreatedInvite> {
    const raw = await this.request<CreatedInvite | { invite: CreatedInvite }>(
      'POST',
      '/api/v1/invites',
    );
    return unwrap<CreatedInvite>(raw, 'invite');
  }

  async inviteInfo(code: string): Promise<InviteInfo> {
    const raw = await this.request<
      Omit<InviteInfo, 'conversation'> & { conversation?: ServerInviteConversation | null }
    >('GET', `/api/v1/invites/${encodeURIComponent(code.trim())}`);

    return {
      ...raw,
      conversation: raw.conversation ? toInviteConversation(raw.conversation) : null,
    };
  }

  async acceptInvite(code: string): Promise<string> {
    const raw = await this.request<string | { conversation_id?: string }>(
      'POST',
      `/api/v1/invites/${encodeURIComponent(code.trim())}/accept`,
    );
    const conversationId = typeof raw === 'string' ? raw : raw.conversation_id;
    if (!conversationId) {
      throw new IpcError('internal', 'Сервер не вернул беседу приглашения');
    }
    return conversationId;
  }

  async createGroupInvite(conversationId: string): Promise<CreatedInvite> {
    const raw = await this.request<CreatedInvite | { invite: CreatedInvite }>(
      'POST',
      `/api/v1/conversations/${encodeURIComponent(conversationId)}/invites`,
    );
    return unwrap<CreatedInvite>(raw, 'invite');
  }

  private async resolveUsername(query: string): Promise<UserDto> {
    // `@nick` — точный ник, а не «первый похожий»: иначе открывается чужой чат.
    const nick = query.trim().replace(/^@/, '').toLowerCase();
    if (!nick) throw new IpcError('not_found', 'Пользователь не найден');

    const items = await this.searchUsers(nick);
    const exact = items.find((user) => (user.username ?? '').toLowerCase() === nick);
    if (!exact) throw new IpcError('not_found', 'Пользователь не найден');
    return exact;
  }

  // ── admin ───────────────────────────────────────────────────────────────

  adminUsers(query: string, before: string | null, limit: number): Promise<AdminUsersResponse> {
    return this.request<AdminUsersResponse>('GET', '/api/v1/admin/users', {
      query: { q: query, before, limit },
    });
  }

  async adminUserDisable(
    userId: string,
    disabled: boolean,
    confirmPassword: string,
  ): Promise<void> {
    await this.request<void>(
      'POST',
      `/api/v1/admin/users/${encodeURIComponent(userId)}/disable`,
      { body: { disabled }, confirmPassword },
    );
  }

  async adminUserResetPassword(
    userId: string,
    confirmPassword: string,
  ): Promise<ResetToken> {
    return this.request<ResetToken>(
      'POST',
      `/api/v1/admin/users/${encodeURIComponent(userId)}/reset-password`,
      { confirmPassword },
    );
  }

  async adminUserDelete(
    userId: string,
    confirmEmail: string,
    confirmPassword: string,
  ): Promise<void> {
    await this.request<void>(
      'DELETE',
      `/api/v1/admin/users/${encodeURIComponent(userId)}`,
      { body: { confirm_email: confirmEmail }, confirmPassword },
    );
  }

  async adminSessions(): Promise<AdminSessionsResponse> {
    const raw = await this.request<{ items?: AdminSessionsResponse['items'] }>(
      'GET',
      '/api/v1/admin/sessions',
    );
    return { items: Array.isArray(raw?.items) ? raw.items : [] };
  }

  async adminSessionRevoke(sessionId: string, confirmPassword: string): Promise<void> {
    await this.request<void>(
      'DELETE',
      `/api/v1/admin/sessions/${encodeURIComponent(sessionId)}`,
      { confirmPassword },
    );
  }

  async adminUserConversations(userId: string): Promise<ConversationDto[]> {
    const raw = await this.request<{ items?: ServerConversation[] } | ServerConversation[]>(
      'GET',
      `/api/v1/admin/users/${encodeURIComponent(userId)}/conversations`,
    );
    return itemsOf(raw).map(toConversationDto);
  }

  async adminConversationMessages(
    conversationId: string,
    before?: string,
    limit = 50,
  ): Promise<MessagePage> {
    const raw = await this.request<{ items?: MessageDto[]; has_more?: boolean }>(
      'GET',
      `/api/v1/admin/conversations/${encodeURIComponent(conversationId)}/messages`,
      { query: { before, limit } },
    );

    return {
      items: Array.isArray(raw?.items) ? raw.items : [],
      has_more: raw?.has_more === true,
    };
  }

  async adminInvites(): Promise<AdminInvitesResponse> {
    const raw = await this.request<{ items?: AdminInvitesResponse['items'] }>(
      'GET',
      '/api/v1/admin/invites',
    );
    return { items: Array.isArray(raw?.items) ? raw.items : [] };
  }

  async adminInviteCreate(confirmPassword: string): Promise<AdminInvite> {
    const raw = await this.request<AdminInvite | { invite: AdminInvite }>(
      'POST',
      '/api/v1/admin/invites',
      { confirmPassword },
    );
    return unwrap<AdminInvite>(raw, 'invite');
  }

  async adminStats(): Promise<AdminStats> {
    const raw = await this.request<AdminStats | { stats: AdminStats }>(
      'GET',
      '/api/v1/admin/stats',
    );
    return unwrap<AdminStats>(raw, 'stats');
  }

  async adminMetrics(minutes = 5): Promise<AdminMetricsResponse> {
    const raw = await this.request<AdminMetricsResponse>(
      'GET',
      '/api/v1/admin/metrics',
      { query: { minutes } },
    );

    return {
      step_sec: Number.isFinite(raw?.step_sec) ? raw.step_sec : 0,
      items: Array.isArray(raw?.items) ? raw.items : [],
    };
  }

  async adminAudit(before: string | null, limit: number): Promise<AdminAuditResponse> {
    const raw = await this.request<{ items?: ServerAuditEntry[]; has_more?: boolean }>(
      'GET',
      '/api/v1/admin/audit',
      { query: { before, limit } },
    );

    return {
      items: (raw.items ?? []).map((entry) => ({
        ...entry,
        id: String(entry.id),
      })),
      has_more: raw.has_more === true,
    };
  }

  adminBlobs(before: string | null, limit: number): Promise<AdminBlobsResponse> {
    return this.request<AdminBlobsResponse>('GET', '/api/v1/admin/blobs', {
      query: { before, limit },
    });
  }

  async adminBlobDelete(sha: string, confirmPassword: string): Promise<void> {
    await this.request<void>(
      'DELETE',
      `/api/v1/admin/blobs/${encodeURIComponent(sha)}`,
      { confirmPassword },
    );
  }

  async adminUploads(): Promise<AdminUploadsResponse> {
    const raw = await this.request<{ items?: AdminUpload[] }>('GET', '/api/v1/admin/uploads');
    return { items: Array.isArray(raw?.items) ? raw.items : [] };
  }

  async adminUploadCancel(id: string, confirmPassword: string): Promise<void> {
    await this.request<void>(
      'DELETE',
      `/api/v1/admin/uploads/${encodeURIComponent(id)}`,
      { confirmPassword },
    );
  }

  // ── stream ──────────────────────────────────────────────────────────────

  streamStart(): Promise<ConnectionState> {
    if (!this.started) {
      this.started = true;
      this.attempt = 0;
      this.connect();
    }

    return Promise.resolve(this.state);
  }

  async streamStop(): Promise<void> {
    this.started = false;
    this.lastSeenId = null;
    this.clearReconnect();
    this.clearPing();

    const socket = this.socket;
    this.socket = null;

    if (socket) {
      socket.onopen = null;
      socket.onmessage = null;
      socket.onerror = null;
      socket.onclose = null;
      try {
        socket.close();
      } catch {
        // Сокет уже закрыт.
      }
    }

    this.setState('disconnected');
  }

  private emitLocal(event: unknown): void {
    for (const handler of this.eventHandlers) {
      handler(event as StreamEvent);
    }
  }

  onEvent(handler: (event: StreamEvent) => void): () => void {
    this.eventHandlers.add(handler);
    return () => {
      this.eventHandlers.delete(handler);
    };
  }

  onState(handler: (state: ConnectionState) => void): () => void {
    this.stateHandlers.add(handler);
    return () => {
      this.stateHandlers.delete(handler);
    };
  }

  private connect(): void {
    if (!this.started) return;

    this.setState(this.attempt === 0 ? 'connecting' : 'reconnecting');

    const scheme = window.location.protocol === 'https:' ? 'wss' : 'ws';
    const url = `${scheme}://${window.location.host}/api/v1/stream`;

    let socket: WebSocket;
    try {
      socket = new WebSocket(url);
    } catch {
      this.scheduleReconnect();
      return;
    }

    this.socket = socket;

    socket.onopen = () => {
      if (this.socket !== socket) return;
      this.attempt = 0;
      this.lastActivity = Date.now();
      this.setState('online');
      // Не null: после обрыва сервер сможет дослать пропущенное с этой точки.
      this.send({ t: 'hello', last_seen_id: this.lastSeenId });
      this.startPing();
    };

    socket.onmessage = (event) => {
      if (this.socket !== socket) return;
      this.lastActivity = Date.now();

      if (typeof event.data !== 'string') return;

      let frame: { t?: unknown } & Record<string, unknown>;
      try {
        frame = JSON.parse(event.data) as { t?: unknown } & Record<string, unknown>;
      } catch {
        return;
      }

      if (frame.t === 'ping') {
        this.send({ t: 'pong' });
        return;
      }
      if (frame.t === 'pong') return;

      if (frame.t === 'message.new') {
        const message = (frame as { message?: { id?: unknown } }).message;
        if (message && typeof message.id === 'string' && message.id) {
          this.lastSeenId = message.id;
        }
      }

      for (const handler of this.eventHandlers) {
        handler(frame as unknown as StreamEvent);
      }
    };

    socket.onerror = () => {
      try {
        socket.close();
      } catch {
        // Закрытие уже идёт.
      }
    };

    socket.onclose = () => {
      if (this.socket !== socket) return;
      this.socket = null;
      this.clearPing();
      if (this.started) this.scheduleReconnect();
    };
  }

  private scheduleReconnect(): void {
    if (!this.started) return;

    this.attempt += 1;
    this.setState('reconnecting');

    const base = Math.min(MAX_BACKOFF_SEC, 2 ** Math.min(this.attempt - 1, 5));
    const jitter = 0.8 + Math.random() * 0.4;
    const delay = Math.max(500, base * jitter * 1000);

    this.clearReconnect();
    this.reconnectTimer = window.setTimeout(() => {
      this.reconnectTimer = null;
      this.connect();
    }, delay);
  }

  private startPing(): void {
    this.clearPing();
    this.pingTimer = window.setInterval(() => {
      if (Date.now() - this.lastActivity > DEAD_MS) {
        const socket = this.socket;
        this.socket = null;
        this.clearPing();

        if (socket) {
          socket.onclose = null;
          try {
            socket.close();
          } catch {
            // Сокет уже закрыт.
          }
        }

        if (this.started) this.scheduleReconnect();
        return;
      }

      this.send({ t: 'ping' });
    }, PING_MS);
  }

  private clearPing(): void {
    if (this.pingTimer !== null) {
      window.clearInterval(this.pingTimer);
      this.pingTimer = null;
    }
  }

  private clearReconnect(): void {
    if (this.reconnectTimer !== null) {
      window.clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
  }

  private send(frame: unknown): void {
    const socket = this.socket;
    if (!socket || socket.readyState !== WebSocket.OPEN) return;

    try {
      socket.send(JSON.stringify(frame));
    } catch {
      // Обрыв заметит onclose.
    }
  }

  private setState(next: ConnectionState): void {
    if (this.state === next) return;
    this.state = next;

    for (const handler of this.stateHandlers) {
      handler(next);
    }
  }
}
