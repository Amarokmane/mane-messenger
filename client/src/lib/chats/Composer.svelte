<script lang="ts">
  import { onDestroy, onMount, tick } from 'svelte';
  import Icon from '../Icon.svelte';
  import { chats } from '../chats.svelte';
  import { drafts as draftStore, type DraftAttachment } from '../drafts.svelte';
  import type { Attachment, ObjectKind, ObjectPayload, Sticker } from '../types';
  import AttachmentGlyph from './AttachmentGlyph.svelte';
  import AttachmentProgress from './AttachmentProgress.svelte';
  import EmojiPicker from './EmojiPicker.svelte';
  import GifPicker from './GifPicker.svelte';
  import StickersPicker from './StickersPicker.svelte';
  import ObjectDialog, { type ContactChoice } from './ObjectDialog.svelte';
  import ImageSendDialog from './ImageSendDialog.svelte';
  import VoiceRecorder from './VoiceRecorder.svelte';
  import {
    formatSize,
    kindOf,
    uploadFile,
    validateFile,
    type RecordedVoice,
  } from './attachments';
  import { replyText, type ReplyView } from './message-meta';

  let {
    conversationId,
    onSend,
    onTyping,
    focusSignal = 0,
    reply = null,
    onCancelReply,
    dropFiles = [],
    dropSignal = 0,
  }: {
    conversationId: string;
    /** false — отправка не удалась, черновик остаётся на месте. */
    onSend: (
      text: string,
      attachments: Attachment[],
      object?: { kind: ObjectKind; payload: ObjectPayload },
    ) => void | boolean | Promise<void | boolean>;
    onTyping?: () => void;
    focusSignal?: number;
    reply?: ReplyView | null;
    onCancelReply?: () => void;
    /** Файлы, брошенные на область чата, а не на сам композер. */
    dropFiles?: File[];
    dropSignal?: number;
  } = $props();

  /** Пять строк по 20.3px + вертикальные отступы 12px. */
  const MAX_HEIGHT = 114;

  /** Галерея — на Android системный выбор медиа. */
  const MEDIA_ACCEPT = 'image/*,video/*';
  /** Проводник — любой файл. */
  const FILE_ACCEPT = '*/*';

  type Draft = DraftAttachment;

  const initialDraft = draftStore.read(conversationId);

  let value = $state(initialDraft.text);
  let field = $state<HTMLTextAreaElement | null>(null);
  let mediaPicker = $state<HTMLInputElement | null>(null);
  let filePicker = $state<HTMLInputElement | null>(null);
  let drafts = $state<DraftAttachment[]>(initialDraft.items);
  let notice = $state('');
  let dragActive = $state(false);
  let sending = $state(false);

  let loadedConversation = conversationId;
  let lastDropSignal = dropSignal;

  /** M21: запись голосового вместо строки ввода. */
  let voiceOpen = $state(false);
  /** M22: изображения ждут выбора «сжать или оригинал» по одному. */
  let imageQueue = $state<File[]>([]);
  let pendingImage = $state<File | null>(null);

  let pickerOpen = $state(false);
  let pickerTab = $state<'emoji' | 'gif' | 'stickers'>('emoji');
  let emojiButton = $state<HTMLButtonElement | null>(null);
  let pickerPop = $state<HTMLDivElement | null>(null);
  let pickerPos = $state({ left: 8, bottom: 80, width: 360, height: 440 });

  /** Меню «+»: вложения и объекты M9. */
  let plusOpen = $state(false);
  let objectKind = $state<ObjectKind | null>(null);

  /** M17: попап упоминаний над полем ввода. */
  let mentionPop = $state<HTMLDivElement | null>(null);
  let mentionOpen = $state(false);
  let mentionStart = $state(0);
  let mentionQuery = $state('');
  let mentionIndex = $state(0);

  const isGroup = $derived(
    chats.active?.id === conversationId && chats.active.kind === 'group',
  );

  const mentionCandidates = $derived.by(() => {
    if (!isGroup) return [];
    const query = mentionQuery.toLowerCase();
    return chats.members
      .filter(
        (member) =>
          member.username !== null &&
          member.username.length > 0 &&
          member.username.toLowerCase().includes(query),
      )
      .sort((a, b) => {
        const aStarts = a.username?.toLowerCase().startsWith(query) ? 0 : 1;
        const bStarts = b.username?.toLowerCase().startsWith(query) ? 0 : 1;
        return aStarts - bStarts || a.name.localeCompare(b.name);
      })
      .slice(0, 8);
  });

  const activeMentionIndex = $derived(
    Math.min(mentionIndex, Math.max(0, mentionCandidates.length - 1)),
  );

  /** Известные собеседники для карточки контакта. */
  const contactChoices = $derived.by<ContactChoice[]>(() => {
    const seen = new Set<string>();
    const list: ContactChoice[] = [];
    for (const conversation of chats.conversations) {
      if (conversation.kind !== 'direct' || !conversation.peerId) continue;
      if (seen.has(conversation.peerId)) continue;
      seen.add(conversation.peerId);
      list.push({
        id: conversation.peerId,
        name: conversation.name,
        username: conversation.username,
        avatarUrl: conversation.avatarUrl,
      });
    }
    return list.sort((a, b) => a.name.localeCompare(b.name, 'ru'));
  });

  let keySeq = 0;
  const pumping = new WeakSet<DraftAttachment[]>();

  const readyCount = $derived(drafts.filter((item) => item.status === 'ready').length);
  const failedCount = $derived(drafts.filter((item) => item.status === 'failed').length);
  const uploading = $derived(
    drafts.some((item) => item.status === 'queued' || item.status === 'uploading'),
  );

  const canSend = $derived(
    !sending && !uploading && (value.trim().length > 0 || readyCount > 0),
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
  async function pump(target: Draft[]): Promise<void> {
    if (pumping.has(target)) return;
    pumping.add(target);

    try {
      for (;;) {
        const item = target.find((draft) => draft.status === 'queued');
        if (!item) break;

        item.status = 'uploading';
        item.progress = null;

        try {
          const file = item.file;
          if (!file) throw new Error('Файл недоступен');

          const attachment = await uploadFile(file, (sent, total) => {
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
      pumping.delete(target);
    }
  }

  /**
   * M22: обычное изображение (не GIF) сначала проходит диалог «сжать/оригинал».
   * Диалоги идут по одному, чтобы очередь вложений не путалась.
   */
  function needsImageChoice(file: File): boolean {
    return kindOf(file.type) === 'image' && file.type !== 'image/gif';
  }

  function nextImageChoice(): void {
    if (pendingImage || imageQueue.length === 0) return;
    pendingImage = imageQueue.shift() ?? null;
  }

  function acceptImage(file: File): void {
    const problem = validateFile(file);
    if (problem) {
      notice = `${pendingImage?.name ?? file.name}: ${problem}`;
    } else {
      queueFiles([file]);
    }
    pendingImage = null;
    nextImageChoice();
  }

  function cancelImage(): void {
    pendingImage = null;
    nextImageChoice();
  }

  /** Файлы из выбора, вставки или drag&drop идут в одну очередь. */
  function addFiles(files: File[]): void {
    if (files.length === 0) return;

    const plain: File[] = [];
    for (const file of files) {
      if (needsImageChoice(file)) imageQueue.push(file);
      else plain.push(file);
    }

    if (plain.length > 0) queueFiles(plain);
    nextImageChoice();
  }

  function queueFiles(files: File[]): void {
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
        name: file.name,
        size: file.size,
        mime: file.type,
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
    void pump(drafts);
  }

  /** M21: запись загружается сразу и уходит отдельным сообщением. */
  async function sendVoice(voice: RecordedVoice): Promise<boolean> {
    try {
      const attachment = await uploadFile(voice.file, undefined, {
        durationMs: voice.durationMs,
        waveform: voice.waveform,
      });
      const result = await onSend('', [attachment]);
      if (result === false) {
        notice = 'Не удалось отправить голосовое';
        return false;
      }
      notice = '';
      return true;
    } catch (cause) {
      notice =
        cause instanceof Error && cause.message
          ? cause.message
          : 'Не удалось отправить голосовое';
      return false;
    }
  }

  /** GIF отправляется сразу по клику, без очереди и второй кнопки. */
  async function sendGifNow(attachment: Attachment): Promise<void> {
    closePicker();
    try {
      await onSend('', [attachment]);
    } catch {
      // Неудачная отправка остаётся в ленте с кнопкой «Повторить».
    }
    field?.focus();
  }

  /** M24: стикер уходит сразу; пузырь рисует лента. */
  async function sendStickerNow(sticker: Sticker): Promise<void> {
    closePicker();
    try {
      await chats.sendSticker(sticker);
    } catch {
      // Ошибка остаётся в ленте как «повторить».
    }
    field?.focus();
  }

  /** Вставка в позицию курсора, а не в конец; фокус возвращается в textarea. */
  async function insertEmoji(char: string): Promise<void> {
    const el = field;
    if (!el) {
      value += char;
      return;
    }

    const start = el.selectionStart ?? value.length;
    const end = el.selectionEnd ?? start;
    value = `${value.slice(0, start)}${char}${value.slice(end)}`;

    await tick();
    el.focus();
    const caret = start + char.length;
    el.setSelectionRange(caret, caret);
    grow();
  }

  /** Поповер над кнопкой, прижат к экрану по горизонтали и по высоте. */
  function placePicker(): void {
    const anchor = emojiButton;
    if (!anchor) return;

    const margin = 8;
    const rect = anchor.getBoundingClientRect();
    const width = Math.max(280, Math.min(380, window.innerWidth - margin * 2));
    const left = Math.min(
      Math.max(margin, rect.left),
      Math.max(margin, window.innerWidth - width - margin),
    );
    const bottom = Math.min(window.innerHeight - margin, window.innerHeight - rect.top + 8);
    const maxHeight = Math.max(160, Math.min(440, rect.top - margin * 2));

    // Явная высота, а не max-height: иначе внутренние height:100% не сжимаются
    // и списки эмодзи/GIF не получают собственную прокрутку.
    pickerPos = { left, bottom, width, height: maxHeight };
  }

  function closePicker(): void {
    pickerOpen = false;
  }

  function togglePicker(): void {
    if (pickerOpen) {
      closePicker();
      return;
    }

    pickerTab = 'emoji';
    pickerOpen = true;
    placePicker();
  }

  function onWindowPointer(event: PointerEvent): void {
    const target = event.target as Node | null;
    if (!target) return;

    if (
      mentionOpen &&
      !mentionPop?.contains(target) &&
      !field?.contains(target)
    ) {
      closeMentions();
    }

    if (!pickerOpen) return;
    if (pickerPop?.contains(target) || emojiButton?.contains(target)) return;
    closePicker();
  }

  function onWindowKey(event: KeyboardEvent): void {
    if (event.key === 'Escape' && mentionOpen) {
      event.stopPropagation();
      closeMentions();
      field?.focus();
      return;
    }
    if (!pickerOpen || event.key !== 'Escape') return;
    event.stopPropagation();
    closePicker();
    field?.focus();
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
    event.stopPropagation();
    addFiles(files);
  }

  function retry(item: Draft): void {
    if (item.status !== 'failed') return;
    item.status = 'queued';
    item.progress = null;
    item.error = '';
    void pump(drafts);
  }

  function remove(item: Draft): void {
    drafts = drafts.filter((draft) => draft.key !== item.key);
    draftStore.remove(loadedConversation, item.key);
    releasePreview(item);
    if (drafts.length === 0) notice = '';
    field?.focus();
  }

  function removeFailed(): void {
    for (const item of drafts) {
      if (item.status === 'failed') {
        releasePreview(item);
        draftStore.remove(loadedConversation, item.key);
      }
    }
    drafts = drafts.filter((item) => item.status !== 'failed');
    field?.focus();
  }

  function pickObject(kind: ObjectKind): void {
    plusOpen = false;
    objectKind = kind;
  }

  /** Объект уходит отдельным сообщением; текст черновика остаётся. */
  async function submitObject(kind: ObjectKind, payload: ObjectPayload): Promise<void> {
    let ok = true;
    try {
      const result = await onSend('', [], { kind, payload });
      ok = result !== false;
    } catch {
      ok = false;
    }
    if (ok) {
      objectKind = null;
      field?.focus();
    }
  }

  async function submit(): Promise<void> {
    if (!canSend || sending) return;

    const conversation = loadedConversation;
    const sentText = value;
    const outgoing = drafts.filter(
      (item) => item.status === 'ready' && item.attachment !== null,
    );
    const attachments = outgoing.map((item) => item.attachment as Attachment);

    sending = true;
    let ok = true;
    try {
      const result = await onSend(sentText, attachments);
      ok = result !== false;
    } catch {
      ok = false;
    } finally {
      sending = false;
    }

    if (!ok) return;

    for (const item of outgoing) {
      releasePreview(item);
      draftStore.remove(conversation, item.key);
    }

    if (loadedConversation === conversation) {
      drafts = drafts.filter(
        (item) => !outgoing.some((sent) => sent.key === item.key),
      );
      if (value === sentText) value = '';
      closeMentions();
      field?.focus();
    }

    if (draftStore.text(conversation) === sentText) {
      draftStore.setText(conversation, '');
    }
  }

  function closeMentions(): void {
    mentionOpen = false;
    mentionQuery = '';
    mentionIndex = 0;
  }

  /**
   * Открывает попап, если перед каретой стоит `@ник` в начале строки или
   * после пробела. Внутри ссылок и email `@` не считается упоминанием.
   */
  function refreshMentions(): void {
    if (!isGroup || !field) {
      closeMentions();
      return;
    }

    const caret = field.selectionStart ?? value.length;
    const before = value.slice(0, caret);
    const match = /(^|\s)@([a-z0-9_]{0,24})$/i.exec(before);
    if (!match) {
      closeMentions();
      return;
    }

    mentionStart = caret - match[2].length - 1;
    mentionQuery = match[2];
    mentionIndex = 0;
    if (!mentionOpen) {
      mentionOpen = true;
      void chats.ensureMembers(conversationId);
    }
  }

  function chooseMention(member: { username: string | null }): void {
    if (!member.username) return;

    const caret = field?.selectionStart ?? mentionStart + mentionQuery.length + 1;
    const inserted = `@${member.username} `;
    value = value.slice(0, mentionStart) + inserted + value.slice(caret);
    const next = mentionStart + inserted.length;
    closeMentions();
    void tick().then(() => {
      field?.focus();
      field?.setSelectionRange(next, next);
      grow();
    });
  }

  function onKeydown(event: KeyboardEvent): void {
    if (mentionOpen) {
      if (event.key === 'ArrowDown') {
        event.preventDefault();
        if (mentionCandidates.length > 0) {
          mentionIndex = (activeMentionIndex + 1) % mentionCandidates.length;
        }
        return;
      }
      if (event.key === 'ArrowUp') {
        event.preventDefault();
        if (mentionCandidates.length > 0) {
          mentionIndex =
            (activeMentionIndex - 1 + mentionCandidates.length) %
            mentionCandidates.length;
        }
        return;
      }
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        closeMentions();
        return;
      }
      if (
        (event.key === 'Enter' || event.key === 'Tab') &&
        !event.shiftKey &&
        !event.isComposing
      ) {
        const member = mentionCandidates[activeMentionIndex];
        if (member) {
          event.preventDefault();
          chooseMention(member);
          return;
        }
        if (event.key === 'Enter') closeMentions();
      }
    }

    if (event.key === 'Enter' && !event.shiftKey && !event.isComposing) {
      event.preventDefault();
      void submit();
    }
  }

  function onInput(): void {
    grow();
    refreshMentions();
    if (value.trim().length > 0) onTyping?.();
  }

  function percentOf(item: Draft): string {
    return item.progress == null ? '' : ` ${Math.round(item.progress * 100)}%`;
  }

  $effect(() => {
    const id = conversationId;
    if (id === loadedConversation) return;

    draftStore.setText(loadedConversation, value);
    draftStore.setItems(loadedConversation, drafts);

    const next = draftStore.read(id);
    loadedConversation = id;
    value = next.text;
    drafts = next.items;
    notice = '';
    dragActive = false;
    sending = false;
    voiceOpen = false;
    pendingImage = null;
    imageQueue = [];
    closePicker();
    closeMentions();
    void tick().then(grow);
  });

  $effect(() => {
    draftStore.setText(loadedConversation, value);
  });

  $effect(() => {
    draftStore.setItems(loadedConversation, drafts);
  });

  /** Файлы, брошенные на ленту, композер забирает через сигнал. */
  $effect(() => {
    if (dropSignal === lastDropSignal) return;
    lastDropSignal = dropSignal;
    if (dropFiles.length > 0) addFiles(dropFiles);
  });

  $effect(() => {
    value;
    grow();
  });

  $effect(() => {
    if (focusSignal > 0) field?.focus();
  });

  onMount(() => {
    const onBack = (event: Event): void => {
      if (voiceOpen) {
        voiceOpen = false;
        event.preventDefault();
        return;
      }
      if (pickerOpen) {
        closePicker();
        event.preventDefault();
        return;
      }
      if (plusOpen) {
        plusOpen = false;
        event.preventDefault();
        return;
      }
      if (mentionOpen) {
        closeMentions();
        event.preventDefault();
      }
    };

    window.addEventListener('mm-back', onBack);
    return () => window.removeEventListener('mm-back', onBack);
  });

  onDestroy(() => {
    draftStore.setText(loadedConversation, value);
    draftStore.setItems(loadedConversation, drafts);
  });
</script>

<svelte:window
  onpointerdown={onWindowPointer}
  onkeydown={onWindowKey}
  onresize={() => pickerOpen && placePicker()}
/>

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
                  name={item.mime.startsWith('video/')
                    ? 'video'
                    : item.mime.startsWith('image/')
                      ? 'image'
                      : 'file'}
                  size={drafts.length > 1 ? 16 : 20}
                />
              {/if}
            </span>

            <span class="draft-info">
              <span class="draft-name" title={item.name}>{item.name}</span>
              <span class="draft-meta num">
                {formatSize(item.size)}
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

  {#if voiceOpen}
    <VoiceRecorder onsend={sendVoice} onclose={() => (voiceOpen = false)} />
  {:else}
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
    <div class="plus">
      <button
        type="button"
        class="icon-button attach"
        class:active={plusOpen}
        title="Прикрепить"
        aria-label="Прикрепить"
        aria-haspopup="menu"
        aria-expanded={plusOpen}
        onclick={() => (plusOpen = !plusOpen)}
      >
        <Icon name="plus" size={18} />
      </button>
      {#if plusOpen}
        <div class="plus-menu" role="menu">
          <button type="button" role="menuitem" onclick={() => { plusOpen = false; mediaPicker?.click(); }}>
            <AttachmentGlyph name="image" size={16} />
            <span>Фото и видео</span>
          </button>
          <button type="button" role="menuitem" onclick={() => { plusOpen = false; filePicker?.click(); }}>
            <AttachmentGlyph name="paperclip" size={16} />
            <span>Файл</span>
          </button>
          <button type="button" role="menuitem" onclick={() => pickObject('event')}>
            <span class="menu-glyph" aria-hidden="true">▤</span>
            <span>Событие</span>
          </button>
          <button type="button" role="menuitem" onclick={() => pickObject('geo')}>
            <span class="menu-glyph" aria-hidden="true">◉</span>
            <span>Место</span>
          </button>
          <button type="button" role="menuitem" onclick={() => pickObject('poll')}>
            <span class="menu-glyph" aria-hidden="true">▥</span>
            <span>Опрос</span>
          </button>
          <button type="button" role="menuitem" onclick={() => pickObject('contact')}>
            <span class="menu-glyph" aria-hidden="true">☺</span>
            <span>Контакт</span>
          </button>
        </div>
      {/if}
    </div>
    <button
      bind:this={emojiButton}
      type="button"
      class="icon-button emoji-toggle"
      class:active={pickerOpen}
      title="Эмодзи, GIF и стикеры"
      aria-label="Эмодзи, GIF и стикеры"
      aria-haspopup="dialog"
      aria-expanded={pickerOpen}
      onclick={togglePicker}
    >
      <svg
        viewBox="0 0 24 24"
        width="18"
        height="18"
        fill="none"
        stroke="currentColor"
        stroke-width="2"
        stroke-linecap="round"
        stroke-linejoin="round"
        aria-hidden="true"
      >
        <circle cx="12" cy="12" r="9" />
        <path d="M8.5 14.5a4.5 4.5 0 0 0 7 0" />
        <path d="M9 9.5h.01M15 9.5h.01" />
      </svg>
    </button>

    <div class="input-wrap">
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

      {#if mentionOpen && isGroup}
        <div
          bind:this={mentionPop}
          class="mention-pop"
          role="listbox"
          aria-label="Упомянуть участника"
        >
          {#if mentionCandidates.length === 0}
            <p class="mention-empty">
              {chats.membersLoading ? 'Загрузка участников…' : 'Нет участников с таким ником'}
            </p>
          {:else}
            {#each mentionCandidates as member, index (member.id)}
              <button
                type="button"
                role="option"
                aria-selected={index === activeMentionIndex}
                class="mention-option"
                class:active={index === activeMentionIndex}
                onmousedown={(event) => event.preventDefault()}
                onclick={() => chooseMention(member)}
              >
                <span class="mention-name">{member.name}</span>
                <span class="mention-handle">@{member.username}</span>
              </button>
            {/each}
          {/if}
        </div>
      {/if}
    </div>

    <button
      type="button"
      class="icon-button mic"
      title="Записать голосовое"
      aria-label="Записать голосовое"
      onclick={() => (voiceOpen = true)}
    >
      <Icon name="mic" size={18} />
    </button>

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
  {/if}

  {#if pickerOpen}
    <div
      bind:this={pickerPop}
      class="picker-pop"
      role="dialog"
      aria-label="Эмодзи, GIF и стикеры"
      style:left={`${pickerPos.left}px`}
      style:bottom={`${pickerPos.bottom}px`}
      style:width={`${pickerPos.width}px`}
      style:height={`${pickerPos.height}px`}
    >
      <div class="picker-tabs" role="tablist" aria-label="Вкладка пикера">
        <button
          type="button"
          role="tab"
          class="picker-tab"
          class:active={pickerTab === 'emoji'}
          aria-selected={pickerTab === 'emoji'}
          onclick={() => (pickerTab = 'emoji')}
        >
          Эмодзи
        </button>
        <button
          type="button"
          role="tab"
          class="picker-tab"
          class:active={pickerTab === 'gif'}
          aria-selected={pickerTab === 'gif'}
          onclick={() => (pickerTab = 'gif')}
        >
          GIF
        </button>
        <button
          type="button"
          role="tab"
          class="picker-tab"
          class:active={pickerTab === 'stickers'}
          aria-selected={pickerTab === 'stickers'}
          onclick={() => (pickerTab = 'stickers')}
        >
          Стикеры
        </button>
      </div>

      <div class="picker-body">
        {#if pickerTab === 'emoji'}
          <EmojiPicker onPick={insertEmoji} />
        {:else if pickerTab === 'gif'}
          <GifPicker onSelect={sendGifNow} />
        {:else}
          <StickersPicker onsend={sendStickerNow} />
        {/if}
      </div>
    </div>
  {/if}

  {#if objectKind}
    <ObjectDialog
      kind={objectKind}
      contacts={contactChoices}
      onsubmit={submitObject}
      onclose={() => (objectKind = null)}
    />
  {/if}

  {#if pendingImage}
    {#key pendingImage}
      <ImageSendDialog
        file={pendingImage}
        onchoose={acceptImage}
        onclose={cancelImage}
      />
    {/key}
  {/if}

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

  .picker-pop {
    position: fixed;
    z-index: 160;
    display: flex;
    flex-direction: column;
    overflow: hidden;
    border: 1px solid color-mix(in srgb, var(--border) 82%, var(--surface));
    border-radius: var(--radius-panel);
    background: var(--surface);
    box-shadow: var(--shadow-float);
  }

  .picker-tabs {
    display: flex;
    flex: none;
    gap: 2px;
    padding: 4px 8px 0;
    border-bottom: 1px solid color-mix(in srgb, var(--border) 70%, transparent);
  }

  .picker-tab {
    flex: 1;
    height: 32px;
    padding: 0;
    border: 0;
    border-bottom: 2px solid transparent;
    border-radius: 8px 8px 0 0;
    background: transparent;
    color: var(--muted);
    font-size: 13px;
    font-weight: 600;
    transition:
      color var(--t) var(--ease),
      border-color var(--t) var(--ease);
  }

  .picker-tab:hover {
    color: var(--text);
  }

  .picker-tab.active {
    border-bottom-color: var(--accent);
    color: var(--text);
  }

  .picker-tab:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
  }

  .picker-body {
    display: flex;
    flex: 1;
    min-height: 0;
    overflow: hidden;
  }

  .picker-body > :global(*) {
    flex: 1;
    min-width: 0;
  }

  .emoji-toggle.active {
    background: color-mix(in srgb, var(--accent) 14%, transparent);
    color: var(--accent);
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

  .plus {
    position: relative;
    flex: none;
  }

  .plus .icon-button.active {
    background: color-mix(in srgb, var(--accent) 14%, transparent);
    color: var(--accent);
  }

  .plus-menu {
    position: absolute;
    bottom: calc(100% + 8px);
    left: 0;
    z-index: 40;
    display: flex;
    flex-direction: column;
    min-width: 178px;
    padding: 5px;
    border: 1px solid var(--border);
    border-radius: 12px;
    background: var(--surface);
    box-shadow: var(--shadow-menu);
  }

  .plus-menu button {
    display: flex;
    align-items: center;
    gap: 9px;
    padding: 7px 9px;
    border: none;
    border-radius: 8px;
    background: none;
    color: var(--text);
    font: inherit;
    font-size: 13px;
    text-align: left;
    cursor: pointer;
  }

  .plus-menu button:hover {
    background: color-mix(in srgb, var(--text) 6%, transparent);
  }

  .menu-glyph {
    display: inline-flex;
    justify-content: center;
    width: 16px;
    color: var(--muted);
    font-size: 14px;
  }

  .input-wrap {
    position: relative;
    display: flex;
    flex: 1;
    min-width: 0;
  }

  .input {
    flex: 1;
    width: 100%;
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

  .mention-pop {
    position: absolute;
    right: 0;
    bottom: calc(100% + 8px);
    left: 0;
    z-index: 130;
    display: flex;
    flex-direction: column;
    max-height: min(280px, 42vh);
    padding: 4px;
    overflow-y: auto;
    border: 1px solid color-mix(in srgb, var(--border) 82%, var(--surface));
    border-radius: 12px;
    background: var(--surface);
    box-shadow: var(--shadow-menu);
  }

  .mention-option {
    display: flex;
    align-items: baseline;
    gap: 8px;
    width: 100%;
    padding: 7px 10px;
    border: 0;
    border-radius: 8px;
    background: transparent;
    color: var(--text);
    font: inherit;
    text-align: left;
    cursor: pointer;
  }

  .mention-option.active {
    background: color-mix(in srgb, var(--accent) 14%, transparent);
  }

  .mention-name {
    overflow: hidden;
    font-size: 13px;
    font-weight: 500;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .mention-handle {
    margin-left: auto;
    color: var(--muted);
    font-size: 12px;
    white-space: nowrap;
  }

  .mention-empty {
    margin: 0;
    padding: 9px 10px;
    color: var(--muted);
    font-size: 12px;
    line-height: 16px;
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
