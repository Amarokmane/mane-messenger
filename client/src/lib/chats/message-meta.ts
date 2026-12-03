import type { ForwardedAuthor, Message, Reply } from '../types';

/** Минимум, который нужен плашке ответа и цитате. */
export type ReplyView = Pick<Reply, 'senderName' | 'excerpt' | 'hasAttachment' | 'deleted'>;

/** Цитата внутри пузыря; null — сообщение не является ответом. */
export function replyOf(message: Message): Reply | null {
  return message.replyTo ?? null;
}

/** Первый автор пересланного сообщения; null — обычное сообщение. */
export function forwardedFromOf(message: Message): ForwardedAuthor | null {
  return message.forwardedFrom ?? null;
}

/** Общий id пачки пересылки; null — обычное сообщение. */
export function forwardBatchOf(message: Message): string | null {
  return message.forwardBatchId ?? null;
}

/** Текст цитаты: «Сообщение удалено», «Вложение» или excerpt. */
export function replyText(reply: ReplyView): string {
  if (reply.deleted) return 'Сообщение удалено';
  return reply.excerpt || (reply.hasAttachment ? 'Вложение' : '');
}

/** Тело сообщения без учёта вложений; удалённое — пусто. */
export function bodyOf(message: Message): string {
  return message.deleted ? '' : message.text;
}

/** Склеенный текст нескольких сообщений — для «Копировать» в выделении. */
export function copyTextOf(messages: Message[]): string {
  return messages
    .map((message) => bodyOf(message).trim())
    .filter((text) => text.length > 0)
    .join('\n\n');
}

/** Копирование с запасным путём для сред без Clipboard API. */
export async function copyToClipboard(text: string): Promise<boolean> {
  if (!text) return false;

  try {
    if (navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch {
    // Ниже — запасной путь через textarea.
  }

  try {
    const area = document.createElement('textarea');
    area.value = text;
    area.setAttribute('readonly', '');
    area.style.position = 'fixed';
    area.style.opacity = '0';
    document.body.appendChild(area);
    area.select();
    const ok = document.execCommand('copy');
    document.body.removeChild(area);
    return ok;
  } catch {
    return false;
  }
}

/** Подпись автора пачки пересылки: первый автор, иначе запасное имя. */
export function authorNameOf(message: Message, ownFallback = 'Вы', peerFallback = ''): string {
  const from = forwardedFromOf(message);
  if (from?.displayName) return from.displayName;
  return message.own ? ownFallback : peerFallback;
}
