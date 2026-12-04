/** Форматы объектов и кадров — контракт §6, §7. Имена полей совпадают с JSON. */

import type { ObjectPayload, PollState } from './types';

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
  delivered_at: number | null;
  read_at: number | null;
  failed_at: number | null;
  fail_reason: string | null;
  /** Контракт §6: удалено «у всех», текст скрыт в обычном API. */
  deleted?: boolean;
  deleted_at?: number | null;
  deleted_by?: string | null;
  /** M9: JSON-payload объекта (`event|geo|poll|contact`); null у текста. */
  payload?: ObjectPayload | null;
  /** M9: агрегат голосов у опроса. */
  poll?: PollState | null;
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
  unread: number;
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
  | { t: 'message.delivered'; conversation_id: string; ids: string[] }
  | { t: 'message.read'; conversation_id: string; up_to: string }
  | { t: 'message.failed'; conversation_id: string; id: string; reason: string }
  | { t: 'message.poll'; id: string; poll: PollState }
  | { t: 'conversation.updated'; id: string }
  | { t: 'presence'; user_id: string; online: boolean }
  | { t: 'typing'; conversation_id: string; user_id: string }
  | { t: 'ping' }
  | { t: 'pong' };
