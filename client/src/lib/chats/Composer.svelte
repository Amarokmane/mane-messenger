<script lang="ts">
  import { onDestroy } from 'svelte';
  import Icon from '../Icon.svelte';
  import type { Attachment } from '../types';
  import AttachmentGlyph from './AttachmentGlyph.svelte';
  import AttachmentProgress from './AttachmentProgress.svelte';
  import { formatSize, uploadFile, validateFile } from './attachments';

  let {
    onSend,
    onTyping,
    focusSignal = 0,
  }: {
    onSend: (text: string, attachment?: Attachment | null) => void;
    onTyping?: () => void;
    focusSignal?: number;
  } = $props();

  /** Пять строк по 20.3px + вертикальные отступы 12px. */
  const MAX_HEIGHT = 114;

  const ACCEPT = 'image/*,video/*,application/pdf,text/plain,application/zip,.pdf,.txt,.zip';

  interface Draft {
    file: File;
    /** Локальный object URL только для картинок. */
    preview: string | null;
    status: 'uploading' | 'ready' | 'failed';
    /** 0…1, null — размер ещё неизвестен. */
    progress: number | null;
    attachment: Attachment | null;
    error: string;
  }

  let value = $state('');
  let field = $state<HTMLTextAreaElement | null>(null);
  let picker = $state<HTMLInputElement | null>(null);
  let draft = $state<Draft | null>(null);
  let notice = $state('');
  let uploadToken = 0;

  const canSend = $derived(
    (draft === null || draft.status === 'ready') &&
      (value.trim().length > 0 || draft?.status === 'ready'),
  );

  function grow(): void {
    const el = field;
    if (!el) return;
    el.style.height = 'auto';
    const next = Math.min(el.scrollHeight, MAX_HEIGHT);
    el.style.height = `${next}px`;
    el.style.overflowY = el.scrollHeight > MAX_HEIGHT ? 'auto' : 'hidden';
  }

  function releasePreview(item: Draft | null): void {
    if (item?.preview) URL.revokeObjectURL(item.preview);
  }

  async function startUpload(token: number, file: File): Promise<void> {
    try {
      const attachment = await uploadFile(file, (sent, total) => {
        if (token !== uploadToken || !draft) return;
        draft.progress = total > 0 ? Math.min(1, sent / total) : null;
      });

      if (token !== uploadToken || !draft) return;
      draft.attachment = attachment;
      draft.progress = 1;
      draft.status = 'ready';
    } catch (cause) {
      if (token !== uploadToken || !draft) return;
      draft.status = 'failed';
      draft.error =
        cause instanceof Error && cause.message
          ? cause.message
          : 'Не удалось загрузить файл';
    }
  }

  function selectFile(event: Event): void {
    const input = event.currentTarget as HTMLInputElement;
    const file = input.files?.[0] ?? null;
    input.value = '';
    if (!file) return;

    const problem = validateFile(file);
    if (problem) {
      notice = problem;
      return;
    }

    notice = '';
    releasePreview(draft);
    uploadToken += 1;

    const item: Draft = {
      file,
      preview: file.type.startsWith('image/') ? URL.createObjectURL(file) : null,
      status: 'uploading',
      progress: null,
      attachment: null,
      error: '',
    };

    draft = item;
    void startUpload(uploadToken, file);
  }

  function retry(): void {
    if (!draft || draft.status === 'uploading') return;
    uploadToken += 1;
    draft.status = 'uploading';
    draft.progress = null;
    draft.error = '';
    void startUpload(uploadToken, draft.file);
  }

  function remove(): void {
    uploadToken += 1;
    releasePreview(draft);
    draft = null;
    notice = '';
    field?.focus();
  }

  function submit(): void {
    if (!canSend) return;

    const attachment = draft?.status === 'ready' ? draft.attachment : null;
    onSend(value, attachment);
    value = '';
    releasePreview(draft);
    draft = null;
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

  $effect(() => {
    value;
    grow();
  });

  $effect(() => {
    if (focusSignal > 0) field?.focus();
  });

  onDestroy(() => {
    releasePreview(draft);
  });
</script>

<div class="composer">
  {#if draft}
    <div class="draft" class:failed={draft.status === 'failed'}>
      <div class="draft-head">
        <span class="thumb" class:image={draft.preview !== null}>
          {#if draft.preview}
            <img src={draft.preview} alt="" />
          {:else}
            <AttachmentGlyph
              name={draft.file.type.startsWith('video/') ? 'video' : 'file'}
              size={20}
            />
          {/if}
        </span>

        <span class="draft-info">
          <span class="draft-name" title={draft.file.name}>{draft.file.name}</span>
          <span class="draft-meta num">
            {formatSize(draft.file.size)}
            {#if draft.status === 'uploading'}
              · загрузка{draft.progress != null ? ` ${Math.round(draft.progress * 100)}%` : ''}
            {:else if draft.status === 'failed'}
              · не загружено
            {/if}
          </span>
        </span>

        <button
          type="button"
          class="icon-button remove"
          title="Убрать вложение"
          aria-label="Убрать вложение"
          onclick={remove}
        >
          <Icon name="close" size={16} />
        </button>
      </div>

      {#if draft.status === 'uploading'}
        <div class="draft-bar">
          <AttachmentProgress value={draft.progress} label="Загрузка вложения" />
        </div>
      {:else if draft.status === 'failed'}
        <p class="draft-error" role="alert">
          <span>{draft.error}</span>
          <button type="button" class="retry" onclick={retry}>Повторить</button>
        </p>
      {/if}
    </div>
  {/if}

  {#if notice}
    <p class="notice" role="alert">{notice}</p>
  {/if}

  <div class="field">
    <input
      bind:this={picker}
      type="file"
      class="picker"
      accept={ACCEPT}
      onchange={selectFile}
      aria-label="Выбрать файл"
    />
    <button
      type="button"
      class="icon-button attach"
      title="Прикрепить файл"
      aria-label="Прикрепить файл"
      onclick={() => picker?.click()}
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
    padding: 8px 16px 10px;
    border-top: 1px solid var(--border);
    background: var(--surface);
  }

  .draft {
    display: flex;
    flex-direction: column;
    gap: 8px;
    margin-bottom: 8px;
    padding: 8px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface-2);
  }

  .draft.failed {
    border-color: color-mix(in srgb, var(--danger) 45%, transparent);
  }

  .draft-head {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
  }

  .thumb {
    display: inline-flex;
    flex: none;
    align-items: center;
    justify-content: center;
    width: 40px;
    height: 40px;
    overflow: hidden;
    border: 1px solid var(--border);
    border-radius: 8px;
    background: var(--surface);
    color: var(--muted);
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
    gap: 4px;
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

  .draft-bar {
    padding: 0 2px;
  }

  .draft-error {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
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
  }

  .field {
    display: flex;
    align-items: flex-end;
    gap: 8px;
    min-height: 42px;
    padding: 4px 4px 4px 8px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface-2);
    transition: border-color var(--t) var(--ease);
  }

  .field:focus-within {
    border-color: var(--accent);
  }

  .picker {
    display: none;
  }

  .icon-button {
    display: inline-flex;
    flex: none;
    align-items: center;
    justify-content: center;
    width: 32px;
    height: 32px;
    border: 1px solid transparent;
    border-radius: 8px;
    background: transparent;
    color: var(--muted);
    transition:
      background-color var(--t) var(--ease),
      color var(--t) var(--ease);
  }

  .icon-button:hover {
    background: var(--surface);
    color: var(--text);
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
    width: 32px;
    height: 32px;
    border: 1px solid transparent;
    border-radius: 999px;
    background: var(--accent);
    color: var(--bg);
    transition:
      background-color var(--t) var(--ease),
      color var(--t) var(--ease);
  }

  .send:disabled {
    border-color: var(--border);
    background: transparent;
    color: var(--muted);
  }

  .send:not(:disabled):hover {
    filter: brightness(1.08);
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
</style>
