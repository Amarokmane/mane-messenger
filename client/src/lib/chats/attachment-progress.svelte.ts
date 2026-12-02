import { onAttachmentEvent } from './attachments';

/** Прогресс передачи: `total` может быть 0, пока сервер не знает размер. */
export interface TransferProgress {
  received: number;
  total: number;
}

interface State {
  downloads: Record<string, TransferProgress>;
  uploads: Record<string, TransferProgress>;
}

/**
 * События `upload:progress {uploadId, sent, total}` и
 * `download:progress {sha, received, total}` приходят из транспорта.
 * Стор только читает их: решения принимают композер и пузырь.
 */
export const transfers = $state<State>({ downloads: {}, uploads: {} });

let started = false;

export function initTransfers(): void {
  if (started) return;
  started = true;

  onAttachmentEvent((event) => {
    if (!event || typeof event !== 'object') return;
    const frame = event as {
      t?: string;
      sha?: string;
      uploadId?: string;
      sent?: number;
      received?: number;
      total?: number;
    };
    const total = typeof frame.total === 'number' ? frame.total : 0;

    if (frame.t === 'download:progress' && typeof frame.sha === 'string') {
      const received = typeof frame.received === 'number' ? frame.received : 0;
      if (total > 0 && received >= total) delete transfers.downloads[frame.sha];
      else transfers.downloads[frame.sha] = { received, total };
      return;
    }

    if (frame.t === 'upload:progress' && typeof frame.uploadId === 'string') {
      const sent = typeof frame.sent === 'number' ? frame.sent : 0;
      if (total > 0 && sent >= total) delete transfers.uploads[frame.uploadId];
      else transfers.uploads[frame.uploadId] = { received: sent, total };
    }
  });
}

export function downloadProgress(sha: string): TransferProgress | null {
  return transfers.downloads[sha] ?? null;
}

export function uploadProgress(uploadId: string): TransferProgress | null {
  return transfers.uploads[uploadId] ?? null;
}

export function clearDownload(sha: string): void {
  delete transfers.downloads[sha];
}

export function clearUpload(uploadId: string): void {
  delete transfers.uploads[uploadId];
}

/** 0…1 или null, если размер ещё неизвестен — тогда полоса неопределённая. */
export function ratio(progress: TransferProgress | null): number | null {
  if (!progress || progress.total <= 0) return null;
  return Math.min(1, Math.max(0, progress.received / progress.total));
}
