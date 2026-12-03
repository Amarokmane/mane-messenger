<script lang="ts">
  import { onDestroy } from 'svelte';
  import Icon from '../Icon.svelte';
  import type { Attachment } from '../types';
  import AttachmentGlyph from './AttachmentGlyph.svelte';
  import AttachmentProgress from './AttachmentProgress.svelte';
  import { formatSize, uploadFile, validateFile } from './attachments';
  import { replyText, type ReplyView } from './message-meta';

  let {
    onSend,
    onTyping,
    focusSignal = 0,
    reply = null,
    onCancelReply,
  }: {
    onSend: (text: string, attachments: Attachment[]) => void;
    onTyping?: () => void;
    focusSignal?: number;
    reply?: ReplyView | null;
    onCancelReply?: () => void;
  } = $props();

  /** Пять строк по 20.3px + вертикальные отступы 12px. */
  const MAX_HEIGHT = 114;

  /** Галерея — на Android системный выбор медиа. */
  const MEDIA_ACCEPT = 'image/*,video/*';
  /** Проводник — любой файл. */
  const FILE_ACCEPT = '*/*';

  type DraftStatus = 'queued' | 'uploading' | 'ready' | 'failed';

  interface Draft {
    key: string;
    file: File;
    /** Локальный object URL только для картинок. */
    preview: string | null;
    status: DraftStatus;
    /** 0…1, null — размер ещё неизвестен. */
    progress: number | null;
    attachment: Attachment | null;
    error: string;
  }

  let value = $state('');
  let field = $state<HTMLTextAreaElement | null>(null);
  let mediaPicker = $state<HTMLInputElement | null>(null);
  let filePicker = $state<HTMLInputElement | null>(null);
  let drafts = $state<Draft[]>([]);
  let notice = $state('');
  let dragActive = $state(false);

  let keySeq = 0;
  let queueBusy = false;

  const readyCount = $derived(drafts.filter((item) => item.status === 'ready').length);
  const failedCount = $derived(drafts.filter((item) => item.status === 'failed').length);
  const uploading = $derived(
    drafts.some((item) => item.status === 'queued' || item.status === 'uploading'),
  );

  const canSend = $derived(
    !uploading && (value.trim().length > 0 || readyCount > 0),
  );

  function grow(): void {
    const el = field;
    if (!el) return;
    el.style.height = 'auto';
    const next = Math.min(el.scrollHeight, MAX_HEIGHT);
    el.style.height = `${next}px`;
    el.style.overflowY = el.scrollHeight > MAX_HEIGHT ? 'auto' : 'hidden';
  }

  function releasePreview(item: Draft): void {
    if (item.preview) URL.revokeObjectURL(item.preview);
  }

  /** Очередь строго последовательная: один файл за раз, у каждого свой прогресс. */
  async function pump(): Promise<void> {
    if (queueBusy) return;
    queueBusy = true;

    try {
      for (;;) {
        const item = drafts.find((draft) => draft.status === 'queued');
        if (!item) break;

        item.status = 'uploading';
        item.progress = null;

        try {
          const attachment = await uploadFile(item.file, (sent, total) => {
            item.progress = total > 0 ? Math.min(1, sent / total) : null;
          });

          item.attachment = attachment;
          item.progress = 1;
          item.status = 'ready';
        } catch (cause) {
          item.status = 'failed';
          item.error =
            cause instanceof Error && cause.message
              ? cause.message
              : 'Не удалось загрузить файл';
        }
      }
    } finally {
      queueBusy = false;
    }
  }

  /** Файлы из выбора, вставки или drag&drop идут в одну очередь. */
  function addFiles(files: File[]): void {
    if (files.length === 0) return;

    const accepted: Draft[] = [];
    const problems: string[] = [];

    for (const file of files) {
      const problem = validateFile(file);
      if (problem) {
        problems.push(files.length > 1 ? `${file.name}: ${problem}` : problem);
        continue;
      }

      keySeq += 1;
      accepted.push({
        key: `draft-${keySeq}`,
        file,
        preview: file.type.startsWith('image/') ? URL.createObjectURL(file) : null,
        status: 'queued',
        progress: null,
        attachment: null,
        error: '',
      });
    }

    notice = problems.join('; ');
    if (accepted.length === 0) return;

    drafts.push(...accepted);
    void pump();
  }

  /** Файлы из одного выбора добавляются в очередь; невалидные отсеиваются. */
  function selectFiles(event: Event): void {
    const input = event.currentTarget as HTMLInputElement;
    const files = Array.from(input.files ?? []);
    input.value = '';
    addFiles(files);
  }

  /**
   * Скриншот в буфере приходит файлом (image/png), а не текстом.
   * Текстовую вставку не трогаем — отдаём textarea.
   */
  function onPaste(event: ClipboardEvent): void {
    const items = event.clipboardData?.items;
    if (!items) return;

    const files: File[] = [];
    for (const item of items) {
      if (item.kind !== 'file') continue;
      const file = item.getAsFile();
      if (file) files.push(file);
    }

    if (files.length === 0) return;

    event.preventDefault();
    event.stopPropagation();
    addFiles(files);
  }

  function onDragOver(event: DragEvent): void {
    if (!event.dataTransfer?.types.includes('Files')) return;
    event.preventDefault();
    event.dataTransfer.dropEffect = 'copy';
    dragActive = true;
  }

  function onDragLeave(event: DragEvent): void {
    const container = event.currentTarget as HTMLElement | null;
    const next = event.relatedTarget as Node | null;
    if (container && next && container.contains(next)) return;
    dragActive = false;
  }

  function onDrop(event: DragEvent): void {
    const files = Array.from(event.dataTransfer?.files ?? []);
    dragActive = false;
    if (files.length === 0) return;
    event.preventDefault();
    addFiles(files);
  }

  function retry(item: Draft): void {
    if (item.status !== 'failed') return;
    item.status = 'queued';
    item.progress = null;
    item.error = '';
    void pump();
  }

  function remove(item: Draft): void {
    drafts = drafts.filter((draft) => draft.key !== item.key);
    releasePreview(item);
    if (drafts.length === 0) notice = '';
    field?.focus();
  }

  function removeFailed(): void {
    for (const item of drafts) {
      if (item.status === 'failed') releasePreview(item);
    }
    drafts = drafts.filter((item) => item.status !== 'failed');
    field?.focus();
  }

  function submit(): void {
    if (!canSend) return;

    const attachments = drafts
      .filter((item) => item.status === 'ready' && item.attachment !== null)
      .map((item) => item.attachment as Attachment);

    onSend(value, attachments);
    value = '';

    for (const item of drafts) releasePreview(item);
    drafts = [];
    notice = '';
    field?.focus();
  }

  function onKeydown(event: KeyboardEvent): void {
    if (event.key === 'Enter' && !event.shiftKey && !event.isComposing) {
      event.preventDefault();
      submit();
    }
  }

  function onInput(): void {
    grow();
    if (value.trim().length > 0) onTyping?.();
  }

  function percentOf(item: Draft): string {
    return item.progress == null ? '' : ` ${Math.round(item.progress * 100)}%`;
  }

  $effect(() => {
    value;
    grow();
  });

  $effect(() => {
    if (focusSignal > 0) field?.focus();
  });

  onDestroy(() => {
    for (const item of drafts) releasePreview(item);
  });
</script>

<div
  class="composer"
  class:dragging={dragActive}
  role="form"
  aria-label="Новое сообщение"
  onpaste={onPaste}
  ondragover={onDragOver}
  ondragleave={onDragLeave}
  ondrop={onDrop}
>
  {#if reply}
    <div class="reply">
      <span class="reply-mark" aria-hidden="true"></span>
      <span class="reply-body">
        <span class="reply-name">{reply.senderName}</span>
        <span class="reply-text" class:deleted={reply.deleted}>{replyText(reply)}</span>
      </span>
      <button
        type="button"
        class="reply-close"
        title="Отменить ответ"
        aria-label="Отменить ответ"
        onclick={() => onCancelReply?.()}
      >
        <Icon name="close" size={14} />
      </button>
    </div>
  {/if}
  {#if drafts.length > 0}
    <div class="drafts">
      {#if drafts.length > 1}
        <div class="queue-head">
          <span class="queue-label">Файлы</span>
          <span class="queue-count num">{readyCount} из {drafts.length}</span>
          {#if failedCount > 0}
            <button type="button" class="queue-clear" onclick={removeFailed}>
              Убрать неудачные
            </button>
          {/if}
        </div>
      {/if}

      <ul class="draft-list">
        {#each drafts as item (item.key)}
          <li
            class="draft-item"
            class:single={drafts.length === 1}
            class:failed={item.status === 'failed'}
          >
            <span class="thumb" class:image={item.preview !== null}>
              {#if item.preview}
                <img src={item.preview} alt="" />
              {:else}
                <AttachmentGlyph
                  name={item.file.type.startsWith('video/') ? 'video' : 'file'}
                  size={drafts.length > 1 ? 16 : 20}
                />
              {/if}
            </span>

            <span class="draft-info">
              <span class="draft-name" title={item.file.name}>{item.file.name}</span>
              <span class="draft-meta num">
                {formatSize(item.file.size)}
                {#if item.status === 'queued'}
                  · в очереди
                {:else if item.status === 'uploading'}
                  · загрузка{percentOf(item)}
                {:else if item.status === 'failed'}
                  · не загружено
                {:else if drafts.length > 1}
                  · готово
                {/if}
              </span>
              {#if item.status === 'uploading'}
                <span class="row-bar">
                  <AttachmentProgress value={item.progress} label="Загрузка вложения" />
                </span>
              {/if}
              {#if item.status === 'failed'}
                <span class="draft-error-text">{item.error}</span>
              {/if}
            </span>

            {#if item.status === 'failed'}
              <button type="button" class="retry" onclick={() => retry(item)}>Повторить</button>
            {/if}

            <button
              type="button"
              class="icon-button remove"
              title="Убрать вложение"
              aria-label="Убрать вложение"
              onclick={() => remove(item)}
            >
              <Icon name="close" size={16} />
            </button>
          </li>
        {/each}
      </ul>

      {#if failedCount > 0}
        <p class="draft-warning" role="status">
          Не загрузилось: {failedCount}. Эти файлы не будут отправлены.
        </p>
      {/if}
    </div>
  {/if}

  {#if notice}
    <p class="notice" role="alert">{notice}</p>
  {/if}

  <div class="field">
    <input
      bind:this={mediaPicker}
      type="file"
      class="picker"
      accept={MEDIA_ACCEPT}
      multiple
      onchange={selectFiles}
      aria-label="Выбрать фото или видео"
    />
    <input
      bind:this={filePicker}
      type="file"
      class="picker"
      accept={FILE_ACCEPT}
      multiple
      onchange={selectFiles}
      aria-label="Выбрать файл"
    />
    <button
      type="button"
      class="icon-button attach"
      title="Фото и видео"
      aria-label="Прикрепить фото или видео"
      onclick={() => mediaPicker?.click()}
    >
      <AttachmentGlyph name="image" size={18} />
    </button>
    <button
      type="button"
      class="icon-button attach"
      title="Файл"
      aria-label="Прикрепить файл"
      onclick={() => filePicker?.click()}
    >
      <AttachmentGlyph name="paperclip" size={18} />
    </button>

    <textarea
      bind:this={field}
      bind:value
      class="input scroll-area"
      rows="1"
      placeholder="Сообщение"
      aria-label="Текст сообщения"
      oninput={onInput}
      onkeydown={onKeydown}
      onpaste={onPaste}
    ></textarea>

    <button
      type="button"
      class="send"
      disabled={!canSend}
      title="Отправить"
      aria-label="Отправить сообщение"
      onclick={submit}
    >
      <Icon name="send" size={16} />
    </button>
  </div>

  <p class="hint">Enter — отправить, Shift+Enter — новая строка</p>
</div>

<style>
  .composer {
    flex: none;
    padding: 8px 16px calc(12px + env(safe-area-inset-bottom));
    background: transparent;
  }

  .reply {
    display: flex;
    align-items: stretch;
    gap: 8px;
    margin-bottom: 8px;
    padding: 7px 8px 7px 10px;
    border: 1px solid color-mix(in srgb, var(--border) 82%, var(--surface));
    border-radius: 12px;
    background: var(--surface);
    box-shadow: var(--shadow-float);
  }

  .reply-mark {
    flex: none;
    width: 3px;
    border-radius: 2px;
    background: var(--accent);
  }

  .reply-body {
    display: flex;
    flex-direction: column;
    gap: 1px;
    min-width: 0;
  }

  .reply-name {
    overflow: hidden;
    color: color-mix(in srgb, var(--accent) 74%, var(--text));
    font-size: 12px;
    font-weight: 600;
    line-height: 1.3;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .reply-text {
    overflow: hidden;
    color: var(--muted);
    font-size: 12px;
    line-height: 1.35;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .reply-text.deleted {
    font-style: italic;
  }

  .reply-close {
    display: inline-flex;
    flex: none;
    align-items: center;
    justify-content: center;
    width: 28px;
    height: 28px;
    margin-left: auto;
    border-radius: 6px;
    color: var(--muted);
  }

  .reply-close:hover {
    background: var(--surface);
    color: var(--text);
  }

  .drafts {
    display: flex;
    flex-direction: column;
    gap: 6px;
    margin-bottom: 8px;
    padding: 8px;
    border: 1px solid color-mix(in srgb, var(--border) 82%, var(--surface));
    border-radius: 12px;
    background: var(--surface);
    box-shadow: var(--shadow-float);
  }

  .queue-head {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
  }

  .queue-label {
    color: var(--text);
    font-size: 12px;
    font-weight: 600;
    line-height: 16px;
  }

  .queue-count {
    color: var(--muted);
    font-size: 12px;
    line-height: 16px;
  }

  .queue-clear {
    margin-left: auto;
    padding: 0;
    border: 0;
    background: transparent;
    color: var(--accent);
    font-size: 12px;
    font-weight: 500;
    line-height: 16px;
  }

  .queue-clear:hover {
    text-decoration: underline;
  }

  .draft-list {
    display: flex;
    flex-direction: column;
    gap: 6px;
    margin: 0;
    padding: 0;
    list-style: none;
  }

  .draft-item {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
  }

  .draft-item.failed {
    align-items: flex-start;
  }

  .thumb {
    display: inline-flex;
    flex: none;
    align-items: center;
    justify-content: center;
    width: 32px;
    height: 32px;
    overflow: hidden;
    border: 1px solid var(--border);
    border-radius: 8px;
    background: var(--surface);
    color: var(--muted);
  }

  .draft-item.single .thumb {
    width: 40px;
    height: 40px;
  }

  .thumb.image {
    border-color: transparent;
    background: var(--bg);
  }

  .thumb img {
    width: 100%;
    height: 100%;
    object-fit: cover;
  }

  .draft-info {
    display: flex;
    flex: 1;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }

  .draft-name {
    overflow: hidden;
    color: var(--text);
    font-size: 13px;
    font-weight: 500;
    line-height: 16px;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .draft-meta {
    color: var(--muted);
    font-size: 12px;
    line-height: 16px;
  }

  .row-bar {
    display: block;
    padding: 2px 0 0;
  }

  .draft-error-text {
    color: var(--danger);
    font-size: 12px;
    line-height: 16px;
    overflow-wrap: anywhere;
  }

  .draft-warning {
    margin: 0;
    color: var(--danger);
    font-size: 12px;
    line-height: 16px;
  }

  .retry {
    flex: none;
    height: 24px;
    padding: 0 8px;
    border: 1px solid color-mix(in srgb, var(--danger) 45%, transparent);
    border-radius: 8px;
    background: transparent;
    color: var(--danger);
    font-size: 12px;
    font-weight: 500;
    line-height: 1;
  }

  .retry:hover {
    background: color-mix(in srgb, var(--danger) 10%, transparent);
  }

  .notice {
    margin: 0 0 8px;
    color: var(--danger);
    font-size: 12px;
    line-height: 16px;
    overflow-wrap: anywhere;
  }

  .field {
    display: flex;
    align-items: flex-end;
    gap: 4px;
    min-height: 48px;
    padding: 6px;
    border: 1px solid color-mix(in srgb, var(--border) 82%, var(--surface));
    border-radius: var(--radius-panel);
    background: var(--surface);
    box-shadow: var(--shadow-float);
    transition:
      border-color var(--t) var(--ease),
      box-shadow var(--t) var(--ease);
  }

  .field:focus-within {
    border-color: color-mix(in srgb, var(--accent) 60%, var(--border));
    box-shadow:
      var(--shadow-float),
      0 0 0 3px color-mix(in srgb, var(--accent) 18%, transparent);
  }

  .picker {
    display: none;
  }

  .icon-button {
    display: inline-flex;
    flex: none;
    align-items: center;
    justify-content: center;
    width: 34px;
    height: 34px;
    border: 1px solid transparent;
    border-radius: 10px;
    background: transparent;
    color: var(--muted);
    transition:
      background-color var(--t) var(--ease),
      color var(--t) var(--ease);
  }

  @media (hover: hover) {
    .icon-button:hover {
      background: color-mix(in srgb, var(--text) 6%, transparent);
      color: var(--text);
    }
  }

  .icon-button:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }

  .input {
    flex: 1;
    min-width: 0;
    min-height: 32px;
    max-height: 114px;
    padding: 6px 0;
    border: 0;
    background: transparent;
    color: var(--text);
    font-size: 14px;
    line-height: 1.45;
    outline: none;
    resize: none;
  }

  .input::placeholder {
    color: var(--muted);
  }

  .input:focus-visible {
    outline: none;
  }

  .send {
    display: inline-flex;
    flex: none;
    align-items: center;
    justify-content: center;
    width: 34px;
    height: 34px;
    border: 1px solid transparent;
    border-radius: 999px;
    background: var(--accent);
    color: var(--accent-text);
    transition:
      background-color var(--t) var(--ease),
      color var(--t) var(--ease),
      transform var(--t) var(--ease);
  }

  .send:disabled {
    border-color: var(--border);
    background: transparent;
    color: var(--muted);
  }

  @media (hover: hover) {
    .send:not(:disabled):hover {
      background: color-mix(in srgb, var(--accent) 88%, var(--text));
    }
  }

  @media (pointer: coarse) {
    .icon-button,
    .send {
      width: 38px;
      height: 38px;
    }

    .field {
      min-height: 46px;
      padding: 4px;
    }

    .input {
      min-height: 30px;
      padding: 5px 0;
      font-size: 15px;
    }

    .hint {
      display: none;
    }
  }

  .composer.dragging .field {
    border-color: color-mix(in srgb, var(--accent) 60%, var(--border));
    box-shadow:
      var(--shadow-float),
      0 0 0 3px color-mix(in srgb, var(--accent) 18%, transparent);
  }

  .send:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }

  .hint {
    margin: 4px 0 0;
    color: var(--muted);
    font-size: 11px;
    line-height: 16px;
  }

  @media (max-width: 640px) {
    .composer {
      padding: 5px 8px calc(8px + env(safe-area-inset-bottom));
    }

    .icon-button,
    .send {
      width: 38px;
      height: 38px;
    }

    .field {
      gap: 2px;
      min-height: 46px;
      padding: 4px;
      border-radius: 13px;
    }

    .input {
      min-height: 30px;
      padding: 5px 0;
      font-size: 15px;
    }

    .hint {
      display: none;
    }
  }
</style>
