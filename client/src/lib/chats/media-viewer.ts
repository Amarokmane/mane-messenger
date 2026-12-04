import type { Attachment, Message } from '../types';
import { albumOf } from './attachments';

/**
 * M25: лента медиа беседы для полноэкранного просмотрщика.
 *
 * Элементы собираются из уже загруженных сообщений в порядке ленты (старые
 * сверху). Ключ `messageId:attachmentId` не зависит от позиции в массиве,
 * поэтому текущий элемент не «съезжает» при догрузке старых страниц.
 */
export interface MediaItem {
  key: string;
  message: Message;
  attachment: Attachment;
}

export function mediaKey(messageId: string, attachmentId: string): string {
  return `${messageId}:${attachmentId}`;
}

/** Удалённые сообщения и протухшие блобы в просмотрщик не попадают. */
function viewable(attachment: Attachment): boolean {
  return !attachment.expired && (attachment.kind === 'image' || attachment.kind === 'video');
}

export function mediaItemsOf(messages: Message[]): MediaItem[] {
  const items: MediaItem[] = [];

  for (const message of messages) {
    if (message.deleted) continue;

    for (const attachment of albumOf(message)) {
      if (!viewable(attachment)) continue;
      items.push({
        key: mediaKey(message.id, attachment.id),
        message,
        attachment,
      });
    }
  }

  return items;
}
