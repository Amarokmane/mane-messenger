import type { MessageDto } from '../api-types';
import { transport } from '../transport';
import type { Attachment, AttachmentKind, Message, ObjectKind, ObjectPayload } from '../types';

/**
 * SPEC-FILES §6: лимиты проверяются до загрузки, чтобы не гонять 50 МБ зря.
 * Сервер проверяет сигнатуру и тип повторно.
 */
export const FILE_LIMIT = 50 * 1024 * 1024;
export const IMAGE_LIMIT = 10 * 1024 * 1024;
/** M21: лимит голосового — 5 минут / 25 МБ. */
export const AUDIO_LIMIT = 25 * 1024 * 1024;

const IMAGE_MIMES = new Set(['image/jpeg', 'image/png', 'image/webp', 'image/gif']);
const VIDEO_MIMES = new Set(['video/mp4', 'video/webm']);
const AUDIO_MIMES = new Set(['audio/webm', 'audio/ogg', 'audio/mp4', 'audio/mpeg', 'audio/wav']);
const FILE_MIMES = new Set([
  'application/pdf',
  'text/plain',
  'application/zip',
  'application/octet-stream',
]);

/** Пустой mime не блокируем: тип определит сервер по сигнатуре (SPEC-FILES §6). */
function supportedType(mime: string): boolean {
  if (!mime) return true;
  return (
    IMAGE_MIMES.has(mime) ||
    VIDEO_MIMES.has(mime) ||
    AUDIO_MIMES.has(mime) ||
    FILE_MIMES.has(mime)
  );
}

export function kindOf(mime: string): AttachmentKind {
  if (IMAGE_MIMES.has(mime) || mime.startsWith('image/')) return 'image';
  if (VIDEO_MIMES.has(mime) || mime.startsWith('video/')) return 'video';
  if (AUDIO_MIMES.has(mime) || mime.startsWith('audio/')) return 'audio';
  return 'file';
}

export function limitFor(mime: string): number {
  const kind = kindOf(mime);
  if (kind === 'image') return IMAGE_LIMIT;
  if (kind === 'audio') return AUDIO_LIMIT;
  return FILE_LIMIT;
}

/** Текст ошибки для пользователя; null — файл можно отправлять. */
export function validateFile(file: File): string | null {
  const kind = kindOf(file.type);
  const limit = kind === 'image' ? IMAGE_LIMIT : kind === 'audio' ? AUDIO_LIMIT : FILE_LIMIT;

  if (!supportedType(file.type)) return 'Тип файла не поддерживается';
  if (file.size === 0) return 'Файл пустой';
  if (file.size > limit) {
    const name = kind === 'image' ? 'Картинка' : kind === 'audio' ? 'Аудиофайл' : 'Файл';
    return `${name} больше ${formatSize(limit)}: ${formatSize(file.size)}`;
  }

  return null;
}

/** «12,4 МБ» — десятичная запятая, как принято в ru-RU. */
export function formatSize(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return '—';
  if (bytes < 1024) return `${Math.round(bytes)} Б`;

  const kb = bytes / 1024;
  if (kb < 1024) return `${Math.round(kb)} КБ`;

  const mb = kb / 1024;
  const text =
    mb >= 100
      ? String(Math.round(mb))
      : mb.toFixed(1).replace('.0', '').replace('.', ',');
  return `${text} МБ`;
}

export function formatDuration(ms: number | null): string | null {
  if (ms == null || ms <= 0) return null;
  const total = Math.round(ms / 1000);
  const minutes = Math.floor(total / 60);
  const seconds = total % 60;
  return `${minutes}:${String(seconds).padStart(2, '0')}`;
}

/** Подпись в списке чатов, когда текста нет. */
export function attachmentLabel(attachment: Attachment): string {
  if (attachment.expired) return 'Файл больше не хранится';
  if (attachment.kind === 'image') return 'Фото';
  if (attachment.kind === 'video') return 'Видео';
  if (attachment.kind === 'audio') return 'Голосовое сообщение';
  return `Файл: ${attachment.name}`;
}

/* ── Транспорт ──────────────────────────────────────────────────────────────
 * Методы появляются в transport.ts параллельно. Интерфейс объявлен здесь,
 * чтобы UI не зависел от порядка мержа: отсутствие метода даёт понятную
 * ошибку, а не падение при импорте.
 */

type Maybe<T> = T | Promise<T>;

export interface AttachmentTransport {
  uploadAttachment(
    file: File,
    onProgress?: (sent: number, total: number) => void,
    meta?: UploadMeta,
  ): Promise<unknown>;
  attachmentPath(sha: string): Maybe<string | null>;
  attachmentDownload(sha: string): Promise<unknown>;
  attachmentOpen(sha: string): Maybe<unknown>;
  attachmentSave(sha: string, name: string): Maybe<unknown>;
  blobUrl(sha: string): Maybe<string | null>;
  thumbUrl(sha: string): Maybe<string | null>;
  onEvent?(handler: (event: unknown) => void): () => void;
}

function api(): AttachmentTransport | null {
  const candidate = transport as unknown as Partial<AttachmentTransport>;
  if (typeof candidate.uploadAttachment !== 'function') return null;
  return candidate as AttachmentTransport;
}

export function attachmentsAvailable(): boolean {
  return api() !== null;
}

export class AttachmentUnavailable extends Error {
  constructor() {
    super('Вложения недоступны в этой сборке');
    this.name = 'AttachmentUnavailable';
  }
}

function requireApi(): AttachmentTransport {
  const found = api();
  if (!found) throw new AttachmentUnavailable();
  return found;
}

/** `attachment` из ответа сервера может быть в конверте `{attachment}`. */
export function toAttachment(raw: unknown): Attachment | null {
  if (!raw || typeof raw !== 'object') return null;

  const source =
    'attachment' in raw && raw.attachment && typeof raw.attachment === 'object'
      ? (raw.attachment as Record<string, unknown>)
      : (raw as Record<string, unknown>);

  if (typeof source.id !== 'string') return null;

  const sha =
    typeof source.sha === 'string'
      ? source.sha
      : typeof source.blob_sha === 'string'
        ? source.blob_sha
        : null;
  if (!sha) return null;

  const kind = source.kind;
  return {
    id: source.id,
    name: typeof source.name === 'string' ? source.name : 'файл',
    mime: typeof source.mime === 'string' ? source.mime : 'application/octet-stream',
    size: typeof source.size === 'number' ? source.size : 0,
    kind:
      kind === 'image' || kind === 'video' || kind === 'audio' || kind === 'file'
        ? kind
        : 'file',
    width: typeof source.width === 'number' ? source.width : null,
    height: typeof source.height === 'number' ? source.height : null,
    durationMs: typeof source.duration_ms === 'number' ? source.duration_ms : null,
    waveform: Array.isArray(source.waveform)
      ? source.waveform
          .filter((value): value is number => typeof value === 'number' && Number.isFinite(value))
          .slice(0, 80)
          .map((value) => Math.max(0, Math.min(100, Math.round(value))))
      : null,
    sha,
    thumb: typeof source.thumb === 'string' ? source.thumb : null,
    expired: source.expired === true,
  };
}

/** Вложение из DTO сообщения; контракт §6 — `attachment` рядом с `body`. */
export function attachmentOf(message: MessageDto): Attachment | null {
  return toAttachment((message as MessageDto & { attachment?: unknown }).attachment ?? null);
}

/**
 * Все вложения сообщения: `attachments[]` (контракт §6), иначе одиночный
 * `attachment`. Дубликаты по `id` отбрасываются: сервер может прислать оба поля.
 */
export function attachmentsOf(message: MessageDto): Attachment[] {
  const raw = (message as MessageDto & { attachments?: unknown }).attachments;
  const list: Attachment[] = [];

  if (Array.isArray(raw)) {
    for (const item of raw) {
      const attachment = toAttachment(item);
      if (attachment) list.push(attachment);
    }
  }

  const single = attachmentOf(message);
  if (single && !list.some((item) => item.id === single.id)) list.unshift(single);

  return list;
}

/** Вложения в модели клиента: массив или одиночное поле. */
export function albumOf(message: Message): Attachment[] {
  const list = (message as Message & { attachments?: Attachment[] }).attachments;
  if (Array.isArray(list) && list.length > 0) return list;
  return message.attachment ? [message.attachment] : [];
}

/** Короткая подпись для списка чатов, когда текста нет. */
export function attachmentsLabel(attachments: Attachment[]): string {
  if (attachments.length === 0) return '';
  if (attachments.length === 1) return attachmentLabel(attachments[0]);

  const count = attachments.length;
  if (attachments.every((item) => item.kind === 'image')) return `Фото: ${count}`;
  if (attachments.every((item) => item.kind === 'video')) return `Видео: ${count}`;
  if (attachments.every((item) => item.kind === 'audio')) return 'Голосовые сообщения';
  return `Вложения: ${count}`;
}

/** M21: метаданные голосового, уходят в `complete` вместе с байтами. */
export interface UploadMeta {
  /** 0–300000 мс. */
  durationMs?: number;
  /** До 80 сэмплов 0–100. */
  waveform?: number[];
}

/** M21: результат записи до загрузки. */
export interface RecordedVoice {
  file: File;
  durationMs: number;
  waveform: number[];
}

export async function uploadFile(
  file: File,
  onProgress?: (sent: number, total: number) => void,
  meta?: UploadMeta,
): Promise<Attachment> {
  const raw = await requireApi().uploadAttachment(file, onProgress, meta);
  const attachment = toAttachment(raw);
  if (!attachment) throw new Error('Сервер не вернул вложение');
  return attachment;
}

export async function localPath(sha: string): Promise<string | null> {
  const found = api();
  if (!found || typeof found.attachmentPath !== 'function') return null;
  try {
    const path = await found.attachmentPath(sha);
    return typeof path === 'string' && path.length > 0 ? path : null;
  } catch {
    return null;
  }
}

export async function openAttachment(sha: string): Promise<void> {
  await requireApi().attachmentOpen(sha);
}

export async function downloadAttachment(sha: string): Promise<void> {
  await requireApi().attachmentDownload(sha);
}

export async function saveAttachment(
  sha: string,
  name?: string,
): Promise<void> {
  await requireApi().attachmentSave(sha, name ?? sha);
}

async function resolveUrl(
  pick: (found: AttachmentTransport) => Maybe<string | null>,
): Promise<string | null> {
  const found = api();
  if (!found) return null;
  try {
    const url = await pick(found);
    return typeof url === 'string' && url.length > 0 ? url : null;
  } catch {
    return null;
  }
}

/** Превью: `thumbUrl`, если сервер его сгенерировал. */
export function thumbnailUrl(sha: string): Promise<string | null> {
  return resolveUrl((found) => found.thumbUrl(sha));
}

/** Полный блоб: для видео и для картинок без превью. */
export function originalUrl(sha: string): Promise<string | null> {
  return resolveUrl((found) => found.blobUrl(sha));
}

/** Один раз на sha: повторные монтирования не качают файл заново. */
const cached = new Set<string>();
const caching = new Map<string, Promise<void>>();

export function isCached(sha: string): boolean {
  return cached.has(sha);
}

/** Положить блоб в локальный кэш (Tauri) — отдаёт прогресс через события. */
export function ensureCached(sha: string): Promise<void> {
  if (cached.has(sha)) return Promise.resolve();
  const running = caching.get(sha);
  if (running) return running;

  const task = downloadAttachment(sha)
    .then(() => {
      cached.add(sha);
    })
    .catch(() => {
      /* прогресс-полоса гаснет, превью остаётся доступным по URL */
    })
    .finally(() => {
      caching.delete(sha);
    });

  caching.set(sha, task);
  return task;
}

export function markCached(sha: string): void {
  cached.add(sha);
}

/** Подписка на `upload:progress` / `download:progress` из транспорта. */
export function onAttachmentEvent(handler: (event: unknown) => void): () => void {
  const found = api();
  if (found && typeof found.onEvent === 'function') return found.onEvent(handler);
  return transport.onEvent(handler as never);
}

/**
 * Отправка сообщения с вложениями: загрузка завершена, уходят только `attachment_id`.
 * Транспорт принимает `attachmentIds`, `replyToId` и `forwardIds` (контракт §5).
 * Возвращает список созданных сообщений: обычная отправка — одно,
 * пересылка пачки — по одному на каждый исходный id.
 */
function sentList(raw: unknown): MessageDto[] {
  if (Array.isArray(raw)) return raw as MessageDto[];
  if (raw && typeof raw === 'object') {
    const messages = (raw as { messages?: unknown }).messages;
    if (Array.isArray(messages)) return messages as MessageDto[];
  }
  return raw ? [raw as MessageDto] : [];
}

export async function sendWithAttachments(
  conversationId: string,
  body: string,
  attachmentIds: string[] = [],
  replyToId: string | null = null,
  forwardIds: string[] = [],
  clientId?: string,
  kind?: ObjectKind | null,
  payload?: ObjectPayload | null,
): Promise<MessageDto[]> {
  // Вызываем метод на самом транспорте: WebTransport использует `this.request`,
  // при отрыве метода от объекта `this` становится undefined.
  const raw = await transport.sendMessage(
    conversationId,
    body,
    attachmentIds,
    replyToId,
    forwardIds,
    clientId,
    kind ?? undefined,
    payload ?? null,
  );
  return sentList(raw);
}
