<script lang="ts">
  import Avatar from '../Avatar.svelte';
  import MapView from './MapView.svelte';
  import type {
    ContactPayload,
    EventPayload,
    GeoPayload,
    ObjectKind,
    ObjectPayload,
    PollPayload,
  } from '../types';

  export interface ContactChoice {
    id: string;
    name: string;
    username: string | null;
    avatarUrl: string | null;
  }

  let {
    kind,
    contacts = [],
    onsubmit,
    onclose,
  }: {
    kind: ObjectKind;
    contacts?: ContactChoice[];
    onsubmit: (kind: ObjectKind, payload: ObjectPayload) => void | Promise<void>;
    onclose: () => void;
  } = $props();

  const TITLE_MAX = 128;
  const NOTE_MAX = 512;
  const QUESTION_MAX = 512;
  const OPTION_MAX = 64;

  function toInputValue(ms: number): string {
    const date = new Date(ms);
    const pad = (value: number) => String(value).padStart(2, '0');
    return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}T${pad(date.getHours())}:${pad(date.getMinutes())}`;
  }

  // ── event ────────────────────────────────────────────────────────────────

  const startDefault = Date.now() + 60 * 60 * 1000;
  let title = $state('');
  let startsAt = $state(toInputValue(startDefault));
  let endsAt = $state(toInputValue(startDefault + 60 * 60 * 1000));
  let location = $state('');
  let note = $state('');
  let noEnd = $state(false);

  // ── geo ──────────────────────────────────────────────────────────────────

  let lat = $state('55.750000');
  let lon = $state('37.610000');
  let label = $state('');
  let locating = $state(false);

  // ── poll ─────────────────────────────────────────────────────────────────

  let question = $state('');
  let options = $state<string[]>(['', '']);
  let multiple = $state(false);

  // ── contact ──────────────────────────────────────────────────────────────

  let contactId = $state('');
  let contactQuery = $state('');

  /** Первый контакт выбирается по умолчанию, не фиксируясь в состоянии. */
  const chosenContactId = $derived(contactId || contacts[0]?.id || '');

  const filteredContacts = $derived(
    contactQuery.trim()
      ? contacts.filter((contact) =>
          `${contact.name} ${contact.username ?? ''}`
            .toLowerCase()
            .includes(contactQuery.trim().toLowerCase()),
        )
      : contacts,
  );
  const selectedContact = $derived(
    contacts.find((contact) => contact.id === chosenContactId) ?? null,
  );

  let error = $state('');
  let sending = $state(false);

  function close(): void {
    if (sending) return;
    onclose();
  }

  function useGeolocation(): void {
    if (!navigator.geolocation) {
      error = 'Геолокация недоступна';
      return;
    }
    locating = true;
    error = '';
    navigator.geolocation.getCurrentPosition(
      (position) => {
        lat = position.coords.latitude.toFixed(6);
        lon = position.coords.longitude.toFixed(6);
        locating = false;
      },
      () => {
        error = 'Не удалось определить местоположение';
        locating = false;
      },
      { enableHighAccuracy: true, timeout: 8000 },
    );
  }

  function addOption(): void {
    if (options.length >= 10) return;
    options = [...options, ''];
  }

  function removeOption(index: number): void {
    if (options.length <= 2) return;
    options = options.filter((_, item) => item !== index);
  }

  function updateOption(index: number, value: string): void {
    options = options.map((item, position) => (position === index ? value : item));
  }

  function buildPayload(): ObjectPayload | string {
    switch (kind) {
      case 'event': {
        const cleanTitle = title.trim();
        if (!cleanTitle) return 'Укажите название события';
        if (cleanTitle.length > TITLE_MAX) return `Название длиннее ${TITLE_MAX} символов`;
        const starts = Date.parse(startsAt);
        if (!Number.isFinite(starts)) return 'Укажите дату и время начала';
        let ends: number | null = null;
        if (!noEnd) {
          ends = Date.parse(endsAt);
          if (!Number.isFinite(ends)) return 'Укажите дату и время окончания';
          if (ends < starts) return 'Окончание раньше начала';
        }
        if (location.trim().length > NOTE_MAX) return `Место длиннее ${NOTE_MAX} символов`;
        if (note.trim().length > NOTE_MAX) return `Описание длиннее ${NOTE_MAX} символов`;
        const payload: EventPayload = {
          title: cleanTitle,
          starts_at: starts,
          ends_at: ends,
          location: location.trim() || null,
          note: note.trim() || null,
        };
        return payload;
      }
      case 'geo': {
        if (!lat.trim() || !lon.trim()) return 'Укажите широту и долготу';
        const latitude = Number(lat.replace(',', '.'));
        const longitude = Number(lon.replace(',', '.'));
        if (!Number.isFinite(latitude) || latitude < -90 || latitude > 90) {
          return 'Широта должна быть от −90 до 90';
        }
        if (!Number.isFinite(longitude) || longitude < -180 || longitude > 180) {
          return 'Долгота должна быть от −180 до 180';
        }
        if (label.trim().length > NOTE_MAX) return `Подпись длиннее ${NOTE_MAX} символов`;
        const payload: GeoPayload = {
          lat: latitude,
          lon: longitude,
          label: label.trim() || null,
        };
        return payload;
      }
      case 'poll': {
        const cleanQuestion = question.trim();
        if (!cleanQuestion) return 'Укажите вопрос';
        if (cleanQuestion.length > QUESTION_MAX) return `Вопрос длиннее ${QUESTION_MAX} символов`;
        const cleanOptions = options.map((option) => option.trim());
        if (cleanOptions.length < 2) return 'Нужно минимум два варианта';
        if (cleanOptions.length > 10) return 'Максимум десять вариантов';
        if (cleanOptions.some((option) => !option)) return 'Заполните все варианты';
        if (cleanOptions.some((option) => option.length > OPTION_MAX)) {
          return `Вариант длиннее ${OPTION_MAX} символов`;
        }
        if (new Set(cleanOptions).size !== cleanOptions.length) {
          return 'Варианты не должны повторяться';
        }
        const payload: PollPayload = {
          question: cleanQuestion,
          options: cleanOptions,
          multiple,
        };
        return payload;
      }
      case 'contact': {
        if (!chosenContactId) return 'Выберите контакт';
        const payload: ContactPayload = { user_id: chosenContactId };
        return payload;
      }
    }
  }

  async function submit(): Promise<void> {
    if (sending) return;
    const payload = buildPayload();
    if (typeof payload === 'string') {
      error = payload;
      return;
    }
    error = '';
    sending = true;
    try {
      await onsubmit(kind, payload);
    } finally {
      sending = false;
    }
  }
</script>

<div
  class="overlay"
  role="presentation"
  onclick={(event) => {
    if (event.target === event.currentTarget) close();
  }}
>
  <div
    class="dialog"
    role="dialog"
    aria-modal="true"
    aria-labelledby="object-title"
    tabindex="-1"
    onkeydown={(event) => {
      if (event.key === 'Escape') close();
    }}
  >
    <header>
      <h2 id="object-title">
        {#if kind === 'event'}Событие{:else if kind === 'geo'}Место{:else if kind === 'poll'}Опрос{:else}Контакт{/if}
      </h2>
      <button type="button" class="close" aria-label="Закрыть" onclick={close}>×</button>
    </header>

    {#if kind === 'event'}
      <div class="body">
        <label class="field">
          <span>Название</span>
          <input bind:value={title} maxlength={TITLE_MAX} placeholder="Встреча" />
        </label>
        <div class="grid">
          <label class="field">
            <span>Начало</span>
            <input type="datetime-local" bind:value={startsAt} />
          </label>
          <label class="field">
            <span>Окончание</span>
            <input type="datetime-local" bind:value={endsAt} disabled={noEnd} />
          </label>
        </div>
        <label class="check">
          <input type="checkbox" bind:checked={noEnd} />
          <span>Без времени окончания</span>
        </label>
        <label class="field">
          <span>Место</span>
          <input bind:value={location} maxlength={NOTE_MAX} placeholder="Офис" />
        </label>
        <label class="field">
          <span>Описание</span>
          <textarea bind:value={note} maxlength={NOTE_MAX} rows="3"></textarea>
        </label>
      </div>
    {:else if kind === 'geo'}
      <div class="body">
        <div class="geo-map">
          <MapView
            lat={Number(lat)}
            lon={Number(lon)}
            interactive
            height="300px"
            onpick={(nextLat, nextLon) => {
              lat = nextLat.toFixed(6);
              lon = nextLon.toFixed(6);
            }}
          />
        </div>
        <div class="geo-row">
          <span class="geo-coords mono">{lat}, {lon}</span>
          <button type="button" class="geo-button" disabled={locating} onclick={useGeolocation}>
            {locating ? 'Определяем…' : 'Моё местоположение'}
          </button>
        </div>
        <label class="field">
          <span>Подпись</span>
          <input bind:value={label} maxlength={NOTE_MAX} placeholder="Кофейня у вокзала" />
        </label>
      </div>
    {:else if kind === 'poll'}
      <div class="body">
        <label class="field">
          <span>Вопрос</span>
          <input bind:value={question} maxlength={QUESTION_MAX} placeholder="Куда пойдём?" />
        </label>
        <div class="options">
          {#each options as option, index (index)}
            <div class="option-row">
              <input
                value={option}
                maxlength={OPTION_MAX}
                placeholder={`Вариант ${index + 1}`}
                oninput={(event) => updateOption(index, event.currentTarget.value)}
              />
              {#if options.length > 2}
                <button type="button" class="remove" aria-label="Удалить вариант" onclick={() => removeOption(index)}>×</button>
              {/if}
            </div>
          {/each}
        </div>
        {#if options.length < 10}
          <button type="button" class="add-option" onclick={addOption}>Добавить вариант</button>
        {/if}
        <label class="check">
          <input type="checkbox" bind:checked={multiple} />
          <span>Можно выбрать несколько ответов</span>
        </label>
      </div>
    {:else}
      <div class="body">
        {#if contacts.length > 4}
          <label class="field">
            <span>Поиск</span>
            <input bind:value={contactQuery} placeholder="Имя или @ник" />
          </label>
        {/if}
        {#if filteredContacts.length === 0}
          <p class="empty">Нет известных контактов</p>
        {:else}
          <ul class="contacts">
            {#each filteredContacts as contact (contact.id)}
              <li>
                <button
                  type="button"
                  class="contact"
                  class:selected={contact.id === chosenContactId}
                  onclick={() => (contactId = contact.id)}
                >
                  <Avatar
                    initials={(contact.name || '?')
                      .split(/\s+/)
                      .slice(0, 2)
                      .map((part) => part[0] ?? '')
                      .join('')
                      .toUpperCase()}
                    size={32}
                    src={contact.avatarUrl}
                  />
                  <span class="contact-name">
                    {contact.name}
                    {#if contact.username}<span class="contact-nick">@{contact.username}</span>{/if}
                  </span>
                </button>
              </li>
            {/each}
          </ul>
        {/if}
        {#if selectedContact}
          <p class="hint">Выбран: {selectedContact.name}</p>
        {/if}
      </div>
    {/if}

    {#if error}
      <p class="error" role="alert">{error}</p>
    {/if}

    <footer>
      <button type="button" class="secondary" onclick={close} disabled={sending}>Отмена</button>
      <button
        type="button"
        class="primary"
        disabled={sending || (kind === 'contact' && contacts.length === 0)}
        onclick={() => void submit()}
      >
        {sending ? 'Отправка…' : 'Отправить'}
      </button>
    </footer>
  </div>
</div>

<style>
  .overlay {
    position: fixed;
    inset: 0;
    z-index: 90;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 16px;
    background: rgb(0 0 0 / 0.45);
  }

  .dialog {
    display: flex;
    flex-direction: column;
    width: min(440px, 100%);
    max-height: min(640px, 100%);
    overflow: hidden;
    border: 1px solid var(--border);
    border-radius: var(--radius-panel);
    background: var(--surface);
    color: var(--text);
    box-shadow: var(--shadow-float);
  }

  header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 14px 16px 10px;
  }

  h2 {
    margin: 0;
    font-size: 16px;
    font-weight: 650;
  }

  .close {
    border: none;
    background: none;
    color: var(--muted);
    font-size: 22px;
    line-height: 1;
    cursor: pointer;
  }

  .body {
    display: flex;
    flex-direction: column;
    gap: 10px;
    padding: 0 16px;
    overflow-y: auto;
  }

  .field {
    display: flex;
    flex-direction: column;
    gap: 5px;
    min-width: 0;
  }

  .field > span {
    color: var(--muted);
    font-size: 12px;
  }

  input,
  textarea {
    width: 100%;
    padding: 8px 10px;
    border: 1px solid var(--border);
    border-radius: 9px;
    background: var(--surface-2, var(--bg));
    color: var(--text);
    font: inherit;
    font-size: 14px;
  }

  textarea {
    resize: vertical;
  }

  input:focus-visible,
  textarea:focus-visible,
  button:focus-visible {
    outline: 2px solid color-mix(in srgb, var(--accent) 60%, transparent);
    outline-offset: 1px;
  }

  .grid {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 10px;
  }

  .check {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: 13px;
    cursor: pointer;
  }

  .check input {
    width: auto;
    accent-color: var(--accent);
  }

  .options {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .option-row {
    display: flex;
    gap: 6px;
  }

  .option-row input {
    flex: 1;
  }

  .remove {
    flex: none;
    width: 34px;
    border: 1px solid var(--border);
    border-radius: 9px;
    background: none;
    color: var(--muted);
    font-size: 18px;
    cursor: pointer;
  }

  .add-option,
  .geo-button {
    align-self: flex-start;
    padding: 6px 10px;
    border: 1px dashed color-mix(in srgb, var(--accent) 50%, transparent);
    border-radius: 8px;
    background: none;
    color: var(--text);
    font: inherit;
    font-size: 13px;
    cursor: pointer;
  }

  .geo-button {
    border-style: solid;
    background: color-mix(in srgb, var(--accent) 10%, transparent);
  }

  .geo-map {
    width: 100%;
  }

  .geo-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    flex-wrap: wrap;
  }

  .geo-coords {
    font-size: 12px;
    color: var(--muted);
  }

  .contacts {
    display: flex;
    flex-direction: column;
    gap: 4px;
    margin: 0;
    padding: 0;
    list-style: none;
    max-height: 280px;
    overflow-y: auto;
  }

  .contact {
    display: flex;
    align-items: center;
    gap: 10px;
    width: 100%;
    padding: 7px 9px;
    border: 1px solid transparent;
    border-radius: 10px;
    background: none;
    color: inherit;
    font: inherit;
    text-align: left;
    cursor: pointer;
  }

  .contact:hover {
    background: color-mix(in srgb, var(--text) 5%, transparent);
  }

  .contact.selected {
    border-color: color-mix(in srgb, var(--accent) 55%, transparent);
    background: color-mix(in srgb, var(--accent) 10%, transparent);
  }

  .contact-name {
    display: flex;
    flex-direction: column;
    gap: 1px;
    min-width: 0;
  }

  .contact-nick,
  .hint,
  .empty {
    color: var(--muted);
    font-size: 12px;
  }

  .hint,
  .empty {
    margin: 2px 0;
  }

  .error {
    margin: 8px 16px 0;
    color: var(--danger);
    font-size: 12px;
  }

  footer {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    padding: 14px 16px 16px;
  }

  footer button {
    padding: 8px 14px;
    border-radius: 9px;
    font: inherit;
    font-size: 13px;
    font-weight: 600;
    cursor: pointer;
  }

  .secondary {
    border: 1px solid var(--border);
    background: none;
    color: var(--text);
  }

  .primary {
    border: 1px solid color-mix(in srgb, var(--accent) 60%, transparent);
    background: var(--accent);
    color: var(--accent-text);
  }

  footer button:disabled {
    opacity: 0.55;
    cursor: default;
  }

  @media (max-width: 520px) {
    .grid {
      grid-template-columns: 1fr;
    }
  }
</style>
