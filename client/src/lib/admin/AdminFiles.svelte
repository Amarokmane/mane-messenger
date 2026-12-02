<script lang="ts">
  import { onMount } from 'svelte';
  import { toAppError } from '../ipc';
  import { transport } from '../transport';
  import AdminIcon from './AdminIcon.svelte';
  import ConfirmModal from './ConfirmModal.svelte';
  import { adminErrorText, formatBytes, formatDateTime } from './format';
  import type { AdminBlob, AdminUpload } from './types';

  const PAGE_SIZE = 50;

  let blobs = $state<AdminBlob[]>([]);
  let blobsHasMore = $state(false);
  let blobsLoading = $state(true);
  let blobsLoadingMore = $state(false);
  let blobsLoaded = $state(false);
  let blobsError = $state('');

  let uploads = $state<AdminUpload[]>([]);
  let uploadsLoading = $state(true);
  let uploadsLoaded = $state(false);
  let uploadsError = $state('');

  let thumbs = $state<Record<string, string | null>>({});

  let blobTarget = $state<AdminBlob | null>(null);
  let uploadTarget = $state<AdminUpload | null>(null);
  let modalBusy = $state(false);
  let modalError = $state('');

  let toast = $state<string | null>(null);
  let toastTimer: number | undefined;

  function showToast(text: string): void {
    toast = text;
    if (toastTimer) window.clearTimeout(toastTimer);
    toastTimer = window.setTimeout(() => {
      toast = null;
      toastTimer = undefined;
    }, 2600);
  }

  async function resolveThumbs(items: AdminBlob[]): Promise<void> {
    const next: Record<string, string | null> = {};

    await Promise.all(
      items
        .filter((blob) => blob.mime.startsWith('image/'))
        .map(async (blob) => {
          try {
            next[blob.sha256] = await transport.thumbUrl(blob.sha256);
          } catch {
            next[blob.sha256] = null;
          }
        }),
    );

    thumbs = { ...thumbs, ...next };
  }

  async function loadBlobs(): Promise<void> {
    blobsLoading = true;
    blobsError = '';

    try {
      const response = await transport.adminBlobs(null, PAGE_SIZE);
      blobs = response.items;
      blobsHasMore = response.has_more;
      await resolveThumbs(blobs);
    } catch (caught) {
      blobsError = adminErrorText(toAppError(caught));
    } finally {
      blobsLoading = false;
      blobsLoaded = true;
    }
  }

  async function loadMoreBlobs(): Promise<void> {
    const last = blobs[blobs.length - 1];
    if (!last || blobsLoadingMore) return;

    blobsLoadingMore = true;
    blobsError = '';

    try {
      const response = await transport.adminBlobs(last.sha256, PAGE_SIZE);
      blobs = [...blobs, ...response.items];
      blobsHasMore = response.has_more;
      await resolveThumbs(response.items);
    } catch (caught) {
      blobsError = adminErrorText(toAppError(caught));
    } finally {
      blobsLoadingMore = false;
    }
  }

  async function loadUploads(): Promise<void> {
    uploadsLoading = true;
    uploadsError = '';

    try {
      const response = await transport.adminUploads();
      uploads = response.items;
    } catch (caught) {
      uploadsError = adminErrorText(toAppError(caught));
    } finally {
      uploadsLoading = false;
      uploadsLoaded = true;
    }
  }

  function blobName(blob: AdminBlob): string {
    return blob.attachments?.[0]?.name ?? blob.sha256.slice(0, 12);
  }

  function blobKind(blob: AdminBlob): 'image' | 'video' | 'file' {
    if (blob.mime.startsWith('image/')) return 'image';
    if (blob.mime.startsWith('video/')) return 'video';
    return 'file';
  }

  async function openBlob(blob: AdminBlob): Promise<void> {
    try {
      await transport.attachmentOpen(blob.sha256);
    } catch (caught) {
      showToast(adminErrorText(toAppError(caught)) || 'Не удалось открыть файл');
    }
  }

  function openBlobDelete(blob: AdminBlob): void {
    modalError = '';
    blobTarget = blob;
  }

  function openUploadCancel(upload: AdminUpload): void {
    modalError = '';
    uploadTarget = upload;
  }

  function closeModal(): void {
    if (modalBusy) return;
    blobTarget = null;
    uploadTarget = null;
    modalError = '';
  }

  async function confirmBlobDelete(password: string): Promise<void> {
    if (!blobTarget) return;

    modalBusy = true;
    modalError = '';

    try {
      await transport.adminBlobDelete(blobTarget.sha256, password);
      blobTarget = null;
      showToast('Файл удалён');
      await loadBlobs();
    } catch (caught) {
      modalError = adminErrorText(toAppError(caught));
    } finally {
      modalBusy = false;
    }
  }

  async function confirmUploadCancel(password: string): Promise<void> {
    if (!uploadTarget) return;

    modalBusy = true;
    modalError = '';

    try {
      await transport.adminUploadCancel(uploadTarget.id, password);
      uploadTarget = null;
      showToast('Загрузка отменена');
      await loadUploads();
    } catch (caught) {
      modalError = adminErrorText(toAppError(caught));
    } finally {
      modalBusy = false;
    }
  }

  onMount(() => {
    void loadBlobs();
    void loadUploads();
  });
</script>

<section class="admin-page files-page" aria-label="Файлы">
  <div class="files-block">
    <header class="block-head">
      <div>
        <h2 class="block-title">На сервере</h2>
        <p class="admin-muted block-sub">Блобы, на которые ссылаются вложения</p>
      </div>
      <button
        type="button"
        class="admin-btn-ghost"
        onclick={() => void loadBlobs()}
        disabled={blobsLoading}
      >
        <AdminIcon name="refresh" size={14} />
        Обновить
      </button>
    </header>

    {#if blobsError}
      <p class="block-error" role="alert">{blobsError}</p>
    {/if}

    {#if blobsLoading && !blobsLoaded}
      <p class="block-hint">Загрузка…</p>
    {:else if blobs.length === 0}
      <p class="block-empty">Файлов нет</p>
    {:else}
      <div class="admin-table-wrap">
        <table class="admin-table">
          <thead>
            <tr>
              <th>Файл</th>
              <th>Размер</th>
              <th>Тип</th>
              <th>Создан</th>
              <th>Истекает</th>
              <th class="num">Вложений</th>
              <th></th>
            </tr>
          </thead>
          <tbody>
            {#each blobs as blob (blob.sha256)}
              <tr>
                <td>
                  <button
                    type="button"
                    class="blob-cell"
                    title={blobName(blob)}
                    onclick={() => void openBlob(blob)}
                  >
                    <span class="thumb" aria-hidden="true">
                      {#if blobKind(blob) === 'image' && thumbs[blob.sha256]}
                        <img class="thumb-img" src={thumbs[blob.sha256]} alt="" />
                      {:else if blobKind(blob) === 'video'}
                        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5">
                          <rect x="2" y="5" width="14" height="14" rx="2" />
                          <path d="m22 8-6 4 6 4z" />
                        </svg>
                      {:else if blobKind(blob) === 'image'}
                        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5">
                          <rect x="3" y="3" width="18" height="18" rx="2" />
                          <circle cx="9" cy="9" r="2" />
                          <path d="m21 15-5-5L5 21" />
                        </svg>
                      {:else}
                        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5">
                          <path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z" />
                          <path d="M14 2v6h6" />
                        </svg>
                      {/if}
                    </span>
                    <span class="blob-name">{blobName(blob)}</span>
                  </button>
                </td>
                <td class="num">{formatBytes(blob.size)}</td>
                <td class="admin-mono">{blob.mime}</td>
                <td class="admin-nowrap">{formatDateTime(blob.created_at)}</td>
                <td class="admin-nowrap">{formatDateTime(blob.expires_at)}</td>
                <td class="num">{blob.attachments?.length ?? 0}</td>
                <td>
                  <div class="admin-actions">
                    <button
                      type="button"
                      class="admin-link danger"
                      onclick={() => openBlobDelete(blob)}
                    >
                      Удалить
                    </button>
                  </div>
                </td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>

      {#if blobsHasMore}
        <div class="block-more">
          <button
            type="button"
            class="admin-btn-ghost"
            disabled={blobsLoadingMore}
            onclick={() => void loadMoreBlobs()}
          >
            {blobsLoadingMore ? 'Загрузка…' : 'Показать ещё'}
          </button>
        </div>
      {/if}
    {/if}
  </div>

  <div class="files-block">
    <header class="block-head">
      <div>
        <h2 class="block-title">Незавершённые загрузки</h2>
        <p class="admin-muted block-sub">Сессии чанковой загрузки, ещё не собранные в блоб</p>
      </div>
      <button
        type="button"
        class="admin-btn-ghost"
        onclick={() => void loadUploads()}
        disabled={uploadsLoading}
      >
        <AdminIcon name="refresh" size={14} />
        Обновить
      </button>
    </header>

    {#if uploadsError}
      <p class="block-error" role="alert">{uploadsError}</p>
    {/if}

    {#if uploadsLoading && !uploadsLoaded}
      <p class="block-hint">Загрузка…</p>
    {:else if uploads.length === 0}
      <p class="block-empty">Незавершённых загрузок нет</p>
    {:else}
      <div class="admin-table-wrap">
        <table class="admin-table">
          <thead>
            <tr>
              <th>Пользователь</th>
              <th>Файл</th>
              <th>Размер</th>
              <th>Получено</th>
              <th>Создан</th>
              <th></th>
            </tr>
          </thead>
          <tbody>
            {#each uploads as upload (upload.id)}
              <tr>
                <td class="admin-nowrap">{upload.user_email}</td>
                <td>
                  <span class="blob-name" title={upload.name}>{upload.name}</span>
                </td>
                <td class="num">{formatBytes(upload.size)}</td>
                <td class="num">{formatBytes(upload.received)}</td>
                <td class="admin-nowrap">{formatDateTime(upload.created_at)}</td>
                <td>
                  <div class="admin-actions">
                    <button
                      type="button"
                      class="admin-link danger"
                      onclick={() => openUploadCancel(upload)}
                    >
                      Отменить
                    </button>
                  </div>
                </td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
    {/if}
  </div>

  {#if toast}
    <div class="files-toast" role="status">{toast}</div>
  {/if}
</section>

{#if blobTarget}
  <ConfirmModal
    title="Удалить файл?"
    description={`Блоб ${blobName(blobTarget)} будет удалён с сервера, вложения помечены «Файл удалён».`}
    confirmLabel="Удалить"
    danger
    busy={modalBusy}
    error={modalError}
    onconfirm={(password) => void confirmBlobDelete(password)}
    oncancel={closeModal}
  />
{/if}

{#if uploadTarget}
  <ConfirmModal
    title="Отменить загрузку?"
    description={`Незавершённая загрузка «${uploadTarget.name}» пользователя ${uploadTarget.user_email} будет удалена.`}
    confirmLabel="Отменить загрузку"
    danger
    busy={modalBusy}
    error={modalError}
    onconfirm={(password) => void confirmUploadCancel(password)}
    oncancel={closeModal}
  />
{/if}

<style>
  .files-page {
    display: flex;
    flex-direction: column;
    gap: 24px;
  }

  .files-block {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }

  .block-head {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 16px;
  }

  .block-title {
    margin: 0;
    font-size: 15px;
    font-weight: 600;
  }

  .block-sub {
    margin: 2px 0 0;
    font-size: 12px;
  }

  .block-hint,
  .block-empty {
    margin: 0;
    padding: 16px;
    border: 1px dashed var(--border);
    border-radius: var(--radius);
    color: var(--muted);
    font-size: 13px;
    text-align: center;
  }

  .block-error {
    margin: 0;
    color: var(--danger);
    font-size: 12px;
  }

  .block-more {
    display: flex;
    justify-content: center;
  }

  .blob-cell {
    display: flex;
    align-items: center;
    gap: 10px;
    max-width: 320px;
    padding: 0;
    border: 0;
    background: none;
    color: inherit;
    font: inherit;
    text-align: left;
    cursor: pointer;
  }

  .blob-cell:hover .blob-name {
    text-decoration: underline;
  }

  .thumb {
    display: flex;
    flex: none;
    align-items: center;
    justify-content: center;
    width: 32px;
    height: 32px;
    overflow: hidden;
    border: 1px solid var(--border);
    border-radius: 6px;
    background: var(--surface-2);
    color: var(--muted);
  }

  .thumb svg {
    width: 18px;
    height: 18px;
  }

  .thumb-img {
    width: 100%;
    height: 100%;
    object-fit: cover;
  }

  .blob-name {
    overflow: hidden;
    font-size: 13px;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .files-toast {
    position: fixed;
    right: 24px;
    bottom: 24px;
    z-index: 60;
    padding: 8px 14px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface-2);
    box-shadow: 0 8px 24px rgb(0 0 0 / 35%);
    font-size: 13px;
  }
</style>
