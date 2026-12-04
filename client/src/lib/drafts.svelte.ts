import type { Attachment } from './types';

export type DraftStatus = 'queued' | 'uploading' | 'ready' | 'failed';

/**
 * Вложение в черновике. Живёт только в памяти: `File`, object URL превью и
 * результат загрузки после перезапуска приложения теряются вместе с файлом.
 */
export interface DraftAttachment {
  key: string;
  /** null — готовое вложение из GIF: файла на диске нет. */
  file: File | null;
  /** Имя и размер дублируются: у GIF нет `File`. */
  name: string;
  size: number;
  mime: string;
  /** Локальный object URL только для картинок. */
  preview: string | null;
  status: DraftStatus;
  /** 0…1, null — размер ещё неизвестен. */
  progress: number | null;
  attachment: Attachment | null;
  error: string;
}

export interface ConversationDraft {
  text: string;
  items: DraftAttachment[];
}

const STORAGE_PREFIX = 'mane.draft.';

function storageKey(conversationId: string): string {
  return `${STORAGE_PREFIX}${conversationId}`;
}

function readText(conversationId: string): string {
  if (typeof localStorage === 'undefined') return '';
  try {
    return localStorage.getItem(storageKey(conversationId)) ?? '';
  } catch {
    return '';
  }
}

function writeText(conversationId: string, text: string): void {
  if (typeof localStorage === 'undefined') return;
  try {
    if (text.length === 0) localStorage.removeItem(storageKey(conversationId));
    else localStorage.setItem(storageKey(conversationId), text);
  } catch {
    // Приватный режим или переполнение — черновик остаётся в памяти.
  }
}

/**
 * Черновики по беседам. Текст переживает перезапуск через localStorage,
 * вложения — только в памяти и привязаны к `conversationId`, а не к позиции
 * в списке чатов.
 */
class DraftsStore {
  private entries = $state<Record<string, ConversationDraft>>({});

  /** Чтение без создания записи: безопасно вызывать во время рендера. */
  read(conversationId: string): ConversationDraft {
    const existing = this.entries[conversationId];
    if (existing) return existing;
    return { text: readText(conversationId), items: [] };
  }

  text(conversationId: string): string {
    return (
      this.entries[conversationId]?.text ?? readText(conversationId)
    );
  }

  setText(conversationId: string, text: string): void {
    if (this.text(conversationId) === text) return;
    const entry = this.ensure(conversationId);
    entry.text = text;
    writeText(conversationId, text);
  }

  setItems(conversationId: string, items: DraftAttachment[]): void {
    const entry = this.ensure(conversationId);
    if (entry.items === items) return;
    entry.items = items;
  }

  remove(conversationId: string, key: string): void {
    const entry = this.entries[conversationId];
    if (!entry) return;
    entry.items = entry.items.filter((item) => item.key !== key);
  }

  clear(conversationId: string): void {
    const entry = this.entries[conversationId];
    if (entry) {
      for (const item of entry.items) this.release(item);
      entry.text = '';
      entry.items = [];
    }
    writeText(conversationId, '');
  }

  release(item: DraftAttachment): void {
    if (item.preview) {
      try {
        URL.revokeObjectURL(item.preview);
      } catch {
        // Object URL уже отозван — не мешает.
      }
      item.preview = null;
    }
  }

  private ensure(conversationId: string): ConversationDraft {
    let entry = this.entries[conversationId];
    if (!entry) {
      entry = { text: readText(conversationId), items: [] };
      this.entries[conversationId] = entry;
    }
    return entry;
  }
}

export const drafts = new DraftsStore();
