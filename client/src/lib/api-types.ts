/** Форматы объектов и кадров — контракт §6, §7. Имена полей совпадают с JSON. */

import type { AttendanceState, ObjectPayload, PollState } from './types';

export type ConnectionState =
  | 'disconnected'
  | 'connecting'
  | 'online'
  | 'reconnecting'
  | 'offline';

export interface UserDto {
  id: string;
  email: string;
  display_name: string;
  username?: string | null;
  avatar_url?: string | null;
  online?: boolean;
  role: 'admin' | 'user';
  disabled: boolean;
  deleted_at: number | null;
  created_at: number;
  last_seen: number | null;
}

/** Контракт §5 «GIF»: результат поиска Giphy. */
export interface GifDto {
  id: string;
  title: string;
  preview_url: string;
  width: number;
  height: number;
}

/** M24: стикер в `GET /api/v1/sticker-packs`. */
export interface StickerDto {
  id: string;
  blob_sha: string;
  url: string;
  created_at: number;
}

/** M24: личный набор стикеров. */
export interface StickerPackDto {
  id: string;
  title: string;
  hidden: boolean;
  stickers: StickerDto[];
}

/** M28: значение правила конфиденциальности. */
export type PrivacyRuleValue = 'all' | 'contacts' | 'nobody';

/** M28: имя правила. */
export type PrivacyRuleName = 'messages' | 'groups' | 'presence' | 'invites' | 'forward';

/** M28: эффект персонального исключения. */
export type PrivacyEffect = 'allow' | 'deny';

/** M28: правила `GET /api/v1/me/privacy`; отсутствующее поле — `all`. */
export interface PrivacyRules {
  messages: PrivacyRuleValue;
  groups: PrivacyRuleValue;
  presence: PrivacyRuleValue;
  invites: PrivacyRuleValue;
  forward: PrivacyRuleValue;
}

/** M28: исключение «контакт → разрешить/запретить» для одного правила. */
export interface PrivacyException {
  subject_id: string;
  display_name: string;
  username: string | null;
  rule: PrivacyRuleName;
  effect: PrivacyEffect;
}

/** M28: ответ `GET /api/v1/me/privacy`. */
export interface PrivacyView {
  rules: PrivacyRules;
  exceptions: PrivacyException[];
}

/** M24: стикер в `payload.sticker` сообщения (`kind='sticker'`). */
export interface StickerRefDto {
  id: string;
  blob_sha: string;
  url: string;
  width: number | null;
  height: number | null;
}

export interface StickerPayloadDto {
  sticker: StickerRefDto;
}

/** Контракт §5 «Превью ссылок»: `GET /api/v1/links/preview`. */
export interface LinkPreviewDto {
  url: string;
  site_name: string | null;
  title: string | null;
  description: string | null;
  image_url: string | null;
}

export interface AttachmentDto {
  id: string;
  name: string;
  mime: string;
  size: number;
  kind: string;
  width: number | null;
  height: number | null;
  duration_ms: number | null;
  /** M21: сэмплы громкости 0–100 (до 80 значений). */
  waveform?: number[] | null;
  blob_sha: string;
  /** Дублирует `blob_sha`: UI и кэш адресуют файл по `sha`. */
  sha?: string;
  thumb: string | null;
  expired: boolean;
}

/** Контракт §5: снимок сообщения, на которое отвечают. */
export interface ReplyDto {
  id: string;
  sender_id: string;
  sender_name: string;
  kind: string;
  /** Тело, схлопнутые пробелы, не длиннее 120 символов. */
  excerpt: string;
  has_attachment: boolean;
  /** Оригинал удалён для всех уже после отправки ответа. */
  deleted: boolean;
}

/** Публичный профиль (`user_public`): без email, роли и служебных полей. */
export interface PublicUserDto {
  id: string;
  display_name: string;
  username?: string | null;
  avatar_url?: string | null;
  online?: boolean;
  last_seen?: number | null;
}

/** Роль участника группы. */
export type GroupRoleDto = 'owner' | 'admin' | 'member';

/** `group_member` из `GET /conversations/{id}/members`. */
export interface GroupMemberDto {
  user: PublicUserDto;
  role: GroupRoleDto;
}

export interface MessageDto {
  id: string;
  conversation_id: string;
  sender_id: string;
  kind: string;
  /** Публичный профиль автора; в группах используется для имени над пузырём. */
  sender?: PublicUserDto | null;
  /** `null` у сообщения, удалённого «у всех»: текст остаётся только в админке. */
  body: string | null;
  client_id: string;
  status: 'sent' | 'delivered' | 'read' | 'failed';
  sent_at: number;
  /** M20: время последнего редактирования, мс; null — не редактировалось. */
  edited_at?: number | null;
  delivered_at: number | null;
  read_at: number | null;
  failed_at: number | null;
  fail_reason: string | null;
  /** Контракт §6: удалено «у всех», текст скрыт в обычном API. */
  deleted?: boolean;
  deleted_at?: number | null;
  deleted_by?: string | null;
  /** M9: JSON-payload объекта (`event|geo|poll|contact`); null у текста. */
  payload?: ObjectPayload | StickerPayloadDto | null;
  /** M9: агрегат голосов у опроса. */
  poll?: PollState | null;
  /** M27: участие в событии; null у остальных типов. */
  attendance?: AttendanceState | null;
  /** Серверная выдержка: «Событие: …», «Опрос: …» и т.п. */
  excerpt?: string;
  /** Контракт §6: вложение рядом с текстом; null — обычное сообщение. */
  attachment?: AttachmentDto | null;
  /** Все вложения сообщения; пусто у обычного текста. */
  attachments?: AttachmentDto[];
  /** Контракт §5: ответ на сообщение; null — обычное сообщение. */
  reply_to?: ReplyDto | null;
  /** Контракт §5: автор пересланного; повторная пересылка сохраняет первого. */
  forwarded_from?: UserDto | null;
  /** Контракт §5: общий ULID пачки пересылки; null — не пересылка. */
  forward_batch_id?: string | null;
  /** M28: автор сообщения разрешил пересылку текущему зрителю. */
  can_forward?: boolean;
  /** M17: id упомянутых участников группы; пусто у direct и без `@ник`. */
  mentions?: string[];
}

export interface ConversationDto {
  id: string;
  kind: 'direct' | 'group';
  /** null у групп. */
  peer: UserDto | null;
  /** Название группы; null у direct. */
  title: string | null;
  /** Аватар группы с версией; null у direct и групп без фото. */
  avatar_url?: string | null;
  /** Роль текущего пользователя; у direct — `member`. */
  role: GroupRoleDto;
  members_count: number;
  last_message: MessageDto | null;
  /** M20: id закреплённого сообщения; null — ничего не закреплено. */
  pinned_message_id?: string | null;
  /** M20: полное закреплённое сообщение (в списке бесед может быть null). */
  pinned_message?: MessageDto | null;
  unread: number;
  /** M19: id первого непрочитанного сообщения; null — непрочитанных нет. */
  first_unread_id?: string | null;
  /** M17: Web Push и клиентские уведомления выключены. */
  muted?: boolean;
  /** M18: личная беседа «Избранное» (direct с самим собой). */
  saved?: boolean;
  updated_at: number;
}

export interface MessagePage {
  items: MessageDto[];
  has_more: boolean;
}

export interface ContactCode {
  code: string;
  expires_at: number;
}

/** Контракт §5 «Внешний вид»: оформление пользователя. */
export type AppearanceTheme = 'dark' | 'light' | 'custom';

export type BackgroundKind = 'preset' | 'custom' | 'none';

export type BackgroundFit = 'cover' | 'contain' | 'tile';

export type AppearanceDensity = 'cozy' | 'compact';

/** Все цвета — `#rrggbb`, обязательны все ключи. */
export interface AppearanceColors {
  bg: string;
  surface: string;
  surface2: string;
  text: string;
  muted: string;
  accent: string;
  accentText: string;
  bubbleOwn: string;
  bubblePeer: string;
}

export interface AppearanceBackground {
  kind: BackgroundKind;
  /** id пресета с сервера; null для `custom` и `none`. */
  presetId: string | null;
  /** 0..40 */
  blur: number;
  /** 0..100 */
  dim: number;
  /** 0..100 */
  opacity: number;
  fit: BackgroundFit;
}

export interface AppearanceFont {
  /** null — шрифт по умолчанию. */
  family: string | null;
  /** 12..20 */
  size: number;
}

export interface Appearance {
  version: 1;
  theme: AppearanceTheme;
  colors: AppearanceColors;
  background: AppearanceBackground;
  font: AppearanceFont;
  /** 0..24 */
  radius: number;
  density: AppearanceDensity;
}

/** `GET/PUT /api/v1/me/appearance`. */
export interface AppearanceEnvelope {
  appearance: Appearance;
  updated_at: number;
}

/** `GET /api/v1/appearance/backgrounds`. */
export interface BackgroundPreset {
  id: string;
  name: string;
  url: string;
  kind: string;
  width: number;
  height: number;
}

/** `GET /api/v1/push/config` — контракт §5 «Web Push». */
export interface PushConfig {
  enabled: boolean;
  public_key: string | null;
}

/** `POST /api/v1/push/subscribe`: поля `PushSubscription.toJSON()` плюс UA. */
export interface PushSubscriptionInput {
  endpoint: string;
  p256dh: string;
  auth: string;
  ua?: string;
}

export type StreamEvent =
  | { t: 'hello'; user_id: string; server_time: number; last_seen_id?: string | null }
  | { t: 'message.new'; message: MessageDto }
  | { t: 'message.edited'; message: MessageDto }
  | { t: 'message.delivered'; conversation_id: string; ids: string[] }
  | { t: 'message.read'; conversation_id: string; up_to: string }
  | { t: 'message.failed'; conversation_id: string; id: string; reason: string }
  | { t: 'message.poll'; id: string; poll: PollState }
  | { t: 'message.event'; id: string; attendance: AttendanceState }
  | {
      /** M27: напоминание, если сервер присылает его по WS. */
      t: 'event.reminder';
      id: string;
      kind?: 'soon' | 'start' | string;
      title?: string;
      starts_at?: number;
      conversation_id?: string;
      message?: MessageDto;
    }
  | { t: 'conversation.updated'; id: string }
  | { t: 'presence'; user_id: string; online: boolean }
  | { t: 'typing'; conversation_id: string; user_id: string }
  | { t: 'ping' }
  | { t: 'pong' };
