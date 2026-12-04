/**
 * Разбор текста сообщения на обычные куски и http(s)-ссылки.
 *
 * Ссылка не превращается в HTML: UI рендерит текстовые сегменты как текст,
 * а ссылки — как `<a>`. Хвостовая пунктуация (`.,;:!?)]}`) отрезается, но
 * парная скобка внутри адреса (`…/Foo_(bar)`) сохраняется.
 */

export interface TextSegment {
  kind: 'text';
  text: string;
}

export interface LinkSegment {
  kind: 'link';
  text: string;
  url: string;
}

export interface MentionSegment {
  kind: 'mention';
  text: string;
  username: string;
}

export type MessageSegment = TextSegment | LinkSegment | MentionSegment;

const URL_PATTERN = /https?:\/\/[^\s<>]+/gi;
/** Упоминание: начало строки/пробел/скобка, затем `@ник` (3–24 символа). */
const MENTION_PATTERN = /(^|[\s(])@[a-z0-9_]{3,24}/gi;
const TRAILING = new Set(['.', ',', ';', ':', '!', '?', ')', ']', '}']);
const OPENERS: Record<string, string> = { ')': '(', ']': '[', '}': '{' };

function countChar(value: string, char: string): number {
  let total = 0;
  for (const item of value) {
    if (item === char) total += 1;
  }
  return total;
}

/** Отрезает хвостовую пунктуацию, не ломая парные скобки внутри URL. */
export function trimLinkTail(raw: string): string {
  let url = raw;

  while (url.length > 0) {
    const last = url[url.length - 1];
    if (!last || !TRAILING.has(last)) break;

    const opener = OPENERS[last];
    if (opener && countChar(url, opener) >= countChar(url, last)) break;

    url = url.slice(0, -1);
  }

  return url;
}

function isSafeLink(url: string): boolean {
  try {
    const parsed = new URL(url);
    return parsed.protocol === 'http:' || parsed.protocol === 'https:';
  } catch {
    return false;
  }
}

export { isSafeLink as isHttpUrl };

/** Делит текст на сегменты, сохраняя пробелы, переносы и эмодзи. */
/** Делит обычный текст на куски и упоминания `@nick`. */
function pushText(segments: MessageSegment[], value: string): void {
  if (!value) return;

  let cursor = 0;
  MENTION_PATTERN.lastIndex = 0;

  for (const match of value.matchAll(MENTION_PATTERN)) {
    const index = match.index ?? 0;
    const raw = match[0];
    const prefix = match[1] ?? '';
    const start = index + prefix.length;

    if (start > cursor) {
      segments.push({ kind: 'text', text: value.slice(cursor, start) });
    }

    const mention = raw.slice(prefix.length);
    segments.push({
      kind: 'mention',
      text: mention,
      username: mention.slice(1),
    });
    cursor = index + raw.length;
  }

  if (cursor < value.length) {
    segments.push({ kind: 'text', text: value.slice(cursor) });
  }
}

/** Делит текст на сегменты, сохраняя пробелы, переносы и эмодзи. */
export function linkify(text: string): MessageSegment[] {
  const segments: MessageSegment[] = [];
  let cursor = 0;

  URL_PATTERN.lastIndex = 0;

  for (const match of text.matchAll(URL_PATTERN)) {
    const index = match.index ?? 0;
    const url = trimLinkTail(match[0]);

    if (!isSafeLink(url)) continue;

    if (index > cursor) {
      pushText(segments, text.slice(cursor, index));
    }

    segments.push({ kind: 'link', text: url, url });
    cursor = index + url.length;
  }

  if (cursor < text.length) {
    pushText(segments, text.slice(cursor));
  }

  return segments;
}

/** Первая http(s)-ссылка сообщения — для превью. */
export function firstLink(text: string): string | null {
  URL_PATTERN.lastIndex = 0;

  for (const match of text.matchAll(URL_PATTERN)) {
    const url = trimLinkTail(match[0]);
    if (isSafeLink(url)) return url;
  }

  return null;
}

/** Домен для подписи карточки, если сервер не вернул `site_name`. */
export function hostOf(url: string): string {
  try {
    return new URL(url).hostname.replace(/^www\./i, '');
  } catch {
    return url;
  }
}
