<script lang="ts">
  import Avatar from '../Avatar.svelte';
  import MapView from './MapView.svelte';
  import { chats } from '../chats.svelte';
  import { toAppError } from '../ipc';
  import { transport } from '../transport';
  import type {
    ContactPayload,
    EventPayload,
    GeoPayload,
    Message,
    PollPayload,
  } from '../types';

  /**
   * Карточка сообщения-объекта M9. Рисуется внутри пузыря, поэтому не
   * задаёт собственный фон и наследует цвет текста от `MessageBubble`.
   */
  let { message }: { message: Message } = $props();

  const payload = $derived(message.payload);
  const kind = $derived(message.kind);

  // ── event ────────────────────────────────────────────────────────────────

  function formatLocal(ms: number): string {
    return new Intl.DateTimeFormat('ru-RU', {
      day: 'numeric',
      month: 'long',
      year: 'numeric',
      hour: '2-digit',
      minute: '2-digit',
    }).format(new Date(ms));
  }

  function eventRange(event: EventPayload): string {
    const start = formatLocal(event.starts_at);
    if (event.ends_at == null) return start;
    // Тот же день — показываем только время окончания.
    const sameDay =
      new Date(event.starts_at).toDateString() === new Date(event.ends_at).toDateString();
    const end = sameDay
      ? new Intl.DateTimeFormat('ru-RU', { hour: '2-digit', minute: '2-digit' }).format(
          new Date(event.ends_at),
        )
      : formatLocal(event.ends_at);
    return `${start} — ${end}`;
  }

  const attendance = $derived(message.attendance);
  const myAttendance = $derived(attendance?.my_status ?? null);
  const goingCount = $derived(attendance?.count ?? 0);
  const canAttend = $derived(
    message.status !== 'sending' && message.status !== 'failed' && !message.deleted,
  );
  let attending = $state(false);
  let attendError = $state('');

  /** «1 идёт», «2 идут», «11 идут», «21 идёт». */
  function goingLabel(count: number): string {
    if (count <= 0) return 'Пока никто не идёт';
    const word = count % 10 === 1 && count % 100 !== 11 ? 'идёт' : 'идут';
    return `${count} ${word}`;
  }

  function eventEnded(event: EventPayload): boolean {
    return (event.ends_at ?? event.starts_at) < Date.now();
  }

  /**
   * Повторный клик по активной кнопке снимает голос (`none`).
   * «Не смогу» необязательно, но сервер поддерживает оба статуса.
   */
  async function attend(event: EventPayload, next: 'going' | 'declined'): Promise<void> {
    if (attending || !canAttend || eventEnded(event)) return;
    const target = myAttendance === next ? 'none' : next;
    attending = true;
    attendError = '';
    try {
      await chats.attendEvent(message.id, target);
    } catch (error) {
      attendError = toAppError(error).message;
    } finally {
      attending = false;
    }
  }

  function icsEscape(value: string): string {
    return value.replace(/\\/g, '\\\\').replace(/\n/g, '\\n').replace(/[,;]/g, (match) => `\\${match}`);
  }

  function icsStamp(ms: number): string {
    return new Date(ms).toISOString().replace(/[-:]/g, '').replace(/\.\d{3}Z$/, 'Z');
  }

  function downloadIcs(event: EventPayload): void {
    const lines = [
      'BEGIN:VCALENDAR',
      'VERSION:2.0',
      'PRODID:-//Mane Messenger//M9//RU',
      'BEGIN:VEVENT',
      `UID:${message.id}@mane-messenger`,
      `DTSTAMP:${icsStamp(Date.now())}`,
      `DTSTART:${icsStamp(event.starts_at)}`,
      ...(event.ends_at != null ? [`DTEND:${icsStamp(event.ends_at)}`] : []),
      `SUMMARY:${icsEscape(event.title)}`,
      ...(event.location ? [`LOCATION:${icsEscape(event.location)}`] : []),
      ...(event.note ? [`DESCRIPTION:${icsEscape(event.note)}`] : []),
      'END:VEVENT',
      'END:VCALENDAR',
    ];
    const blob = new Blob([lines.join('\r\n')], { type: 'text/calendar;charset=utf-8' });
    const url = URL.createObjectURL(blob);
    const link = document.createElement('a');
    link.href = url;
    link.download = `${event.title.slice(0, 40) || 'event'}.ics`;
    link.rel = 'noopener';
    document.body.appendChild(link);
    link.click();
    link.remove();
    window.setTimeout(() => URL.revokeObjectURL(url), 1000);
  }

  // ── geo ──────────────────────────────────────────────────────────────────

  function osmUrl(geo: GeoPayload): string {
    return `https://www.openstreetmap.org/?mlat=${geo.lat}&mlon=${geo.lon}#map=16/${geo.lat}/${geo.lon}`;
  }

  async function openMap(geo: GeoPayload): Promise<void> {
    try {
      await transport.openUrl(osmUrl(geo));
    } catch {
      window.open(osmUrl(geo), '_blank', 'noopener,noreferrer');
    }
  }

  // ── poll ─────────────────────────────────────────────────────────────────

  let selected = $state<number[]>([]);
  let voting = $state(false);
  let voteError = $state('');
  /** У ещё не отправленного/неудачного сообщения голосовать нельзя. */
  const canVote = $derived(message.status !== 'sending' && message.status !== 'failed');

  const poll = $derived(payload && 'options' in payload ? (payload as PollPayload) : null);
  const pollState = $derived(message.poll);
  const myVote = $derived(pollState?.my_vote ?? []);
  const total = $derived(pollState?.total ?? 0);
  const hasVoted = $derived(myVote.length > 0);

  /** Процент по варианту; 0, пока голосов нет. */
  function share(index: number): number {
    if (!pollState || total === 0) return 0;
    return Math.round(((pollState.votes[index] ?? 0) / total) * 100);
  }

  function pick(index: number): void {
    if (!poll) return;
    if (poll.multiple) {
      // Первый клик после голосования стартует с уже выбранных вариантов.
      const base = selected.length > 0 ? selected : myVote;
      selected = base.includes(index)
        ? base.filter((item) => item !== index)
        : [...base, index];
      return;
    }
    void vote([index]);
  }

  async function vote(options: number[]): Promise<void> {
    if (voting || options.length === 0) return;
    voting = true;
    voteError = '';
    try {
      await chats.votePoll(message.id, options);
      selected = [];
    } catch (error) {
      voteError = toAppError(error).message;
    } finally {
      voting = false;
    }
  }

  // ── contact ──────────────────────────────────────────────────────────────

  const contact = $derived(
    payload && 'user_id' in payload ? (payload as ContactPayload) : null,
  );
  const profile = $derived(contact ? chats.userById(contact.user_id) : null);
  /** Сервер кладёт имя в excerpt «Контакт: Имя» — запасной источник. */
  const excerptName = $derived(
    message.excerpt?.replace(/^Контакт:\s*/, '').trim() ?? '',
  );
  const contactName = $derived(profile?.name || excerptName || 'Контакт');
  const contactInitials = $derived(
    contactName
      .trim()
      .split(/\s+/)
      .slice(0, 2)
      .map((part) => part[0] ?? '')
      .join('')
      .toUpperCase(),
  );

  let opening = $state(false);
  let contactError = $state('');

  async function writeContact(): Promise<void> {
    if (!contact || opening) return;
    opening = true;
    contactError = '';
    try {
      await chats.openWithId(contact.user_id);
    } catch (error) {
      contactError = toAppError(error).message;
    } finally {
      opening = false;
    }
  }
</script>

{#if kind === 'event' && payload && 'title' in payload}
  {@const event = payload as EventPayload}
  <div class="card">
    <div class="card-head">
      <span class="glyph" aria-hidden="true">
        <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round">
          <rect x="3" y="5" width="18" height="16" rx="2" />
          <path d="M16 3v4M8 3v4M3 11h18" />
        </svg>
      </span>
      <span class="card-label">Событие{message.own ? ' · вы организатор' : ''}</span>
    </div>
    <p class="card-title">{event.title}</p>
    <p class="card-meta">{eventRange(event)}</p>
    {#if event.location}
      <p class="card-meta">{event.location}</p>
    {/if}
    {#if event.note}
      <p class="card-note">{event.note}</p>
    {/if}

    <div class="event-attend">
      <p class="card-meta attend-count">{goingLabel(goingCount)}</p>
      {#if eventEnded(event)}
        <p class="card-meta">Событие завершено</p>
      {:else}
        <div class="attend-row">
          <button
            type="button"
            class="card-action attend"
            class:active={myAttendance === 'going'}
            aria-pressed={myAttendance === 'going'}
            disabled={attending || !canAttend}
            onclick={() => void attend(event, 'going')}
          >
            {myAttendance === 'going' ? 'Вы участвуете' : 'Участвую'}
          </button>
          <button
            type="button"
            class="card-action attend secondary"
            class:active={myAttendance === 'declined'}
            aria-pressed={myAttendance === 'declined'}
            disabled={attending || !canAttend}
            onclick={() => void attend(event, 'declined')}
          >
            {myAttendance === 'declined' ? 'Вы не сможете' : 'Не смогу'}
          </button>
        </div>
      {/if}
      {#if attendError}
        <p class="card-error" role="alert">{attendError}</p>
      {/if}
    </div>

    <button type="button" class="card-action" onclick={() => downloadIcs(event)}>
      Скачать .ics
    </button>
  </div>
{:else if kind === 'geo' && payload && 'lat' in payload}
  {@const geo = payload as GeoPayload}
  <div class="card">
    <div class="card-head">
      <span class="glyph" aria-hidden="true">
        <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round">
          <path d="M12 21s7-5.3 7-11a7 7 0 1 0-14 0c0 5.7 7 11 7 11Z" />
          <circle cx="12" cy="10" r="2.5" />
        </svg>
      </span>
      <span class="card-label">Геоточка</span>
    </div>
    {#if geo.label}
      <p class="card-title">{geo.label}</p>
    {/if}
    <div class="geo-map">
      <MapView lat={geo.lat} lon={geo.lon} height="170px" />
    </div>
    <p class="card-meta mono">{geo.lat.toFixed(5)}, {geo.lon.toFixed(5)}</p>
    <button type="button" class="card-action" onclick={() => void openMap(geo)}>
      Открыть в картах
    </button>
  </div>
{:else if kind === 'poll' && poll}
  {@const stateView = pollState}
  <div class="card poll">
    <div class="card-head">
      <span class="glyph" aria-hidden="true">
        <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round">
          <path d="M4 20V10M10 20V4M16 20v-7M22 20H2" />
        </svg>
      </span>
      <span class="card-label">{poll.multiple ? 'Опрос · несколько ответов' : 'Опрос'}</span>
    </div>
    <p class="card-title">{poll.question}</p>

    <div class="poll-options">
      {#each poll.options as option, index (index)}
        {@const chosen = myVote.includes(index) || selected.includes(index)}
        {@const percent = share(index)}
        {#if poll.multiple}
          <label class="poll-option" class:chosen>
            <input
              type="checkbox"
              checked={(selected.length > 0 ? selected : myVote).includes(index)}
              disabled={voting || !canVote}
              onchange={() => pick(index)}
            />
            <span class="poll-fill" style:width="{percent}%"></span>
            <span class="poll-option-text">{option}</span>
            <span class="poll-count">{stateView?.votes[index] ?? 0}</span>
            <span class="poll-percent">{percent}%</span>
          </label>
        {:else}
          <button
            type="button"
            class="poll-option as-button"
            class:chosen
            disabled={voting || !canVote}
            onclick={() => pick(index)}
          >
            <span class="poll-fill" style:width="{percent}%"></span>
            <span class="poll-option-text">{option}</span>
            <span class="poll-count">{stateView?.votes[index] ?? 0}</span>
            <span class="poll-percent">{percent}%</span>
          </button>
        {/if}
      {/each}
    </div>

    <div class="poll-foot">
      <span class="card-meta">{total} {total === 1 ? 'голос' : total < 5 ? 'голоса' : 'голосов'}</span>
      {#if poll.multiple}
        <button
          type="button"
          class="card-action"
          disabled={voting || !canVote || selected.length === 0}
          onclick={() => void vote(selected)}
        >
          {hasVoted ? 'Изменить голос' : 'Голосовать'}
        </button>
      {:else if hasVoted}
        <span class="voted">Ваш голос: {poll.options[myVote[0]] ?? '—'}</span>
      {/if}
    </div>
    {#if voteError}
      <p class="card-error" role="alert">{voteError}</p>
    {/if}
  </div>
{:else if kind === 'contact' && contact}
  <div class="card contact">
    <div class="contact-row">
      <Avatar initials={contactInitials} size={40} src={profile?.avatarUrl ?? null} />
      <div class="contact-body">
        <p class="card-title">{contactName}</p>
        {#if profile?.username}
          <p class="card-meta">@{profile.username}</p>
        {/if}
      </div>
      <button
        type="button"
        class="card-action"
        disabled={opening}
        onclick={() => void writeContact()}
      >
        Написать
      </button>
    </div>
    {#if contactError}
      <p class="card-error" role="alert">{contactError}</p>
    {/if}
  </div>
{:else}
  <p class="card-unsupported">Неподдерживаемое сообщение</p>
{/if}

<style>
  .card {
    display: flex;
    flex-direction: column;
    gap: 5px;
    min-width: 210px;
    max-width: 340px;
    padding: 10px 12px;
    border: 1px solid color-mix(in srgb, var(--text) 12%, transparent);
    border-radius: var(--radius-card);
    background: color-mix(in srgb, var(--text) 4%, transparent);
  }

  .geo-map {
    width: 100%;
    margin: 2px 0;
  }

  .card-head {
    display: flex;
    align-items: center;
    gap: 6px;
    color: var(--muted);
  }

  .glyph {
    display: inline-flex;
  }

  .card-label {
    font-size: 11px;
    font-weight: 600;
    letter-spacing: 0.03em;
    text-transform: uppercase;
  }

  .card-title {
    margin: 0;
    font-size: 14px;
    font-weight: 600;
    line-height: 1.35;
    overflow-wrap: anywhere;
  }

  .card-meta {
    margin: 0;
    color: var(--muted);
    font-size: 12px;
    line-height: 1.4;
    overflow-wrap: anywhere;
  }

  .mono {
    font-family: var(--mono);
  }

  .card-note {
    margin: 2px 0 0;
    font-size: 13px;
    line-height: 1.45;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }

  .card-action {
    align-self: flex-start;
    margin-top: 4px;
    padding: 5px 10px;
    border: 1px solid color-mix(in srgb, var(--accent) 40%, transparent);
    border-radius: 8px;
    background: color-mix(in srgb, var(--accent) 12%, transparent);
    color: inherit;
    font: inherit;
    font-size: 12px;
    font-weight: 600;
    cursor: pointer;
    transition: background-color var(--t) var(--ease), opacity var(--t) var(--ease);
  }

  .card-action:hover:not(:disabled) {
    background: color-mix(in srgb, var(--accent) 22%, transparent);
  }

  .card-action:disabled {
    opacity: 0.55;
    cursor: default;
  }

  .event-attend {
    display: flex;
    flex-direction: column;
    gap: 5px;
    margin-top: 2px;
  }

  .attend-row {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }

  .attend-row .card-action {
    margin-top: 0;
  }

  .card-action.attend.active {
    border-color: color-mix(in srgb, var(--accent) 70%, transparent);
    background: color-mix(in srgb, var(--accent) 24%, transparent);
  }

  .card-action.secondary {
    border-color: color-mix(in srgb, var(--text) 18%, transparent);
    background: transparent;
  }

  .card-action.secondary:hover:not(:disabled) {
    background: color-mix(in srgb, var(--text) 8%, transparent);
  }

  .card-action.secondary.active {
    border-color: color-mix(in srgb, var(--text) 35%, transparent);
    background: color-mix(in srgb, var(--text) 10%, transparent);
  }

  .attend-count {
    margin: 0;
  }

  .card-error {
    margin: 0;
    color: var(--danger, #d9534f);
    font-size: 12px;
    line-height: 1.4;
    overflow-wrap: anywhere;
  }

  .poll-options {
    display: flex;
    flex-direction: column;
    gap: 4px;
    margin-top: 4px;
  }

  .poll-option {
    position: relative;
    display: flex;
    align-items: center;
    gap: 8px;
    overflow: hidden;
    padding: 7px 9px;
    border: 1px solid color-mix(in srgb, var(--text) 10%, transparent);
    border-radius: 9px;
    background: transparent;
    color: inherit;
    font: inherit;
    font-size: 13px;
    text-align: left;
    cursor: pointer;
  }

  .poll-option.as-button {
    width: 100%;
  }

  .poll-option.chosen {
    border-color: color-mix(in srgb, var(--accent) 55%, transparent);
  }

  .poll-option input {
    position: relative;
    z-index: 1;
    flex: none;
    accent-color: var(--accent);
  }

  .poll-fill {
    position: absolute;
    inset: 0 auto 0 0;
    background: color-mix(in srgb, var(--accent) 16%, transparent);
    pointer-events: none;
    transition: width var(--t) var(--ease);
  }

  .poll-option-text,
  .poll-count,
  .poll-percent {
    position: relative;
    z-index: 1;
  }

  .poll-option-text {
    flex: 1;
    overflow-wrap: anywhere;
  }

  .poll-count {
    color: var(--muted);
    font-size: 11px;
  }

  .poll-percent {
    min-width: 34px;
    font-size: 11px;
    font-weight: 600;
    text-align: right;
  }

  .poll-foot {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    margin-top: 3px;
  }

  .poll-foot .card-action {
    margin-top: 0;
  }

  .voted {
    color: var(--muted);
    font-size: 11px;
  }

  .contact-row {
    display: flex;
    align-items: center;
    gap: 10px;
  }

  .contact-body {
    flex: 1;
    min-width: 0;
  }

  .contact .card-action {
    margin-top: 0;
  }

  .card-error {
    margin: 2px 0 0;
    color: var(--danger);
    font-size: 12px;
  }

  .card-unsupported {
    margin: 0;
    color: var(--muted);
    font-size: 13px;
    font-style: italic;
  }
</style>
