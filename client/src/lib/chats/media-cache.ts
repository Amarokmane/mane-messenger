/**
 * Локальный кэш GIF в браузере.
 *
 * Сервер держит GIF сутки, дальше блоб удаляется. Если пользователь уже видел
 * гифку, она остаётся в IndexedDB и продолжает воспроизводиться без сервера.
 * Кэш ограничен по количеству и объёму, старые записи вытесняются.
 */

const DB_NAME = 'mm-media';
const DB_VERSION = 1;
const STORE = 'gifs';
const MAX_ITEMS = 60;
const MAX_BYTES = 64 * 1024 * 1024;
const MAX_AGE_MS = 30 * 24 * 60 * 60 * 1000;

interface GifEntry {
  sha: string;
  blob: Blob;
  savedAt: number;
}

let dbPromise: Promise<IDBDatabase | null> | null = null;
const urls = new Map<string, string>();

function openDb(): Promise<IDBDatabase | null> {
  if (dbPromise) return dbPromise;

  dbPromise = new Promise((resolve) => {
    if (typeof indexedDB === 'undefined') {
      resolve(null);
      return;
    }

    const request = indexedDB.open(DB_NAME, DB_VERSION);
    request.onupgradeneeded = () => {
      const db = request.result;
      if (!db.objectStoreNames.contains(STORE)) {
        db.createObjectStore(STORE, { keyPath: 'sha' });
      }
    };
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => resolve(null);
    request.onblocked = () => resolve(null);
  });

  return dbPromise;
}

function read(sha: string): Promise<GifEntry | null> {
  return openDb().then(
    (db) =>
      new Promise((resolve) => {
        if (!db) {
          resolve(null);
          return;
        }
        try {
          const request = db.transaction(STORE, 'readonly').objectStore(STORE).get(sha);
          request.onsuccess = () => resolve((request.result as GifEntry) ?? null);
          request.onerror = () => resolve(null);
        } catch {
          resolve(null);
        }
      }),
  );
}

function trim(db: IDBDatabase): void {
  try {
    const tx = db.transaction(STORE, 'readwrite');
    const store = tx.objectStore(STORE);
    const all = store.getAll();
    all.onsuccess = () => {
      const items = (all.result as GifEntry[]).sort((a, b) => a.savedAt - b.savedAt);
      let bytes = items.reduce((sum, item) => sum + item.blob.size, 0);

      for (const item of items) {
        if (items.length <= MAX_ITEMS && bytes <= MAX_BYTES) break;
        store.delete(item.sha);
        items.splice(items.indexOf(item), 1);
        bytes -= item.blob.size;
      }
    };
  } catch {
    /* кэш не критичен */
  }
}

function write(sha: string, blob: Blob): Promise<void> {
  return openDb().then(
    (db) =>
      new Promise((resolve) => {
        if (!db) {
          resolve();
          return;
        }
        try {
          const tx = db.transaction(STORE, 'readwrite');
          tx.objectStore(STORE).put({ sha, blob, savedAt: Date.now() } satisfies GifEntry);
          tx.oncomplete = () => {
            trim(db);
            resolve();
          };
          tx.onerror = () => resolve();
          tx.onabort = () => resolve();
        } catch {
          resolve();
        }
      }),
  );
}

function remember(sha: string, blob: Blob): string {
  const url = URL.createObjectURL(blob);
  urls.set(sha, url);
  return url;
}

/**
 * URL гифки: сначала память, затем IndexedDB, затем сервер.
 * Если сервер уже удалил блоб, но копия есть локально — вернёт локальную.
 */
export async function cachedGifUrl(sha: string): Promise<string | null> {
  const known = urls.get(sha);
  if (known) return known;

  const entry = await read(sha);
  const fresh = entry && Date.now() - entry.savedAt < MAX_AGE_MS;
  if (fresh && entry) return remember(sha, entry.blob);

  try {
    const response = await fetch(`/api/v1/blobs/${encodeURIComponent(sha)}`, {
      credentials: 'include',
    });
    if (!response.ok) throw new Error(`blob ${response.status}`);
    const blob = await response.blob();
    void write(sha, blob);
    return remember(sha, blob);
  } catch {
    if (entry) return remember(sha, entry.blob);
    return null;
  }
}
