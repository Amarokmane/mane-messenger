/**
 * Кастомный фон живёт только на этом устройстве: байты в IndexedDB,
 * в localStorage и на сервере — лишь `background.kind = "custom"`.
 */

const DB_NAME = 'mm-appearance';
const DB_VERSION = 1;
const STORE = 'backgrounds';
const KEY = 'custom';

function openDb(): Promise<IDBDatabase> {
  return new Promise((resolve, reject) => {
    if (typeof indexedDB === 'undefined') {
      reject(new Error('IndexedDB недоступен'));
      return;
    }

    const request = indexedDB.open(DB_NAME, DB_VERSION);

    request.onupgradeneeded = () => {
      const db = request.result;
      if (!db.objectStoreNames.contains(STORE)) db.createObjectStore(STORE);
    };
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error ?? new Error('Не удалось открыть IndexedDB'));
  });
}

function run<T>(
  mode: IDBTransactionMode,
  action: (store: IDBObjectStore) => IDBRequest<T>,
): Promise<T> {
  return openDb().then(
    (db) =>
      new Promise<T>((resolve, reject) => {
        const tx = db.transaction(STORE, mode);
        const request = action(tx.objectStore(STORE));
        request.onsuccess = () => resolve(request.result);
        request.onerror = () => reject(request.error ?? new Error('Ошибка IndexedDB'));
        tx.oncomplete = () => db.close();
        tx.onerror = () => {
          db.close();
          reject(tx.error ?? new Error('Ошибка IndexedDB'));
        };
      }),
  );
}

export async function saveCustomBackground(blob: Blob): Promise<void> {
  await run('readwrite', (store) => store.put(blob, KEY));
}

export async function loadCustomBackground(): Promise<Blob | null> {
  const value = await run<unknown>('readonly', (store) => store.get(KEY));
  return value instanceof Blob ? value : null;
}

/** CSP Tauri разрешает `data:` в img-src, а `blob:` — нет. */
export function blobToDataUrl(blob: Blob): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () =>
      typeof reader.result === 'string'
        ? resolve(reader.result)
        : reject(new Error('Не удалось прочитать изображение'));
    reader.onerror = () => reject(reader.error ?? new Error('Не удалось прочитать изображение'));
    reader.readAsDataURL(blob);
  });
}

export async function removeCustomBackground(): Promise<void> {
  await run('readwrite', (store) => store.delete(KEY));
}
