import type { MessageDto, StreamEvent } from './api-types';
import { focusState } from './focus.svelte';
import { notifications } from './notifications.svelte';
import type { AttendanceStatus, EventPayload, Message } from './types';

/**
 * M27: локальные напоминания о начале событий, где пользователь идёт.
 *
 * Пока приложение открыто, для каждого будущего `starts_at` стоит таймер.
 * В момент начала показываем системное уведомление (Tauri или Notification
 * API). Окно в фокусе не уведомляем: пользователь и так видит карточку.
 *
 * Дедупликация общая для локального таймера и WS-кадра `event.reminder`:
 * ключ `${messageId}:${kind}` (`start` | `soon`), тот же ключ уходит в
 * `notifications.notify`, где тоже есть защита от повторов.
 */

const MAX_TIMEOUT_MS = 2_147_483_647;
const SHOWN_LIMIT = 200;
const FALLBACK_TITLE = 'Событие';

type ReminderKind = 'soon' | 'start';

interface TrackedEvent {
  id: string;
  conversationId: string;
  title: string;
  startsAt: number;
  status: AttendanceStatus | null;
}

export interface ReminderFrame {
  id: string;
  kind?: string;
  title?: string;
  starts_at?: number;
  conversation_id?: string;
  message?: MessageDto;
}

function eventPayloadOf(message: Message): EventPayload | null {
  if (message.kind !== 'event') return null;
  const payload = message.payload;
  if (!payload || !('starts_at' in payload)) return null;
  return payload as EventPayload;
}

function eventPayloadOfDto(dto: MessageDto): EventPayload | null {
  const payload = dto.payload;
  if (!payload || !('starts_at' in payload)) return null;
  return payload as EventPayload;
}

function formatWhen(ms: number): string {
  if (!Number.isFinite(ms) || ms <= 0) return '';
  const date = new Date(ms);
  const today = new Date();
  const sameDay = date.toDateString() === today.toDateString();
  try {
    return new Intl.DateTimeFormat('ru-RU', {
      ...(sameDay ? {} : { day: 'numeric', month: 'short' }),
      hour: '2-digit',
      minute: '2-digit',
    }).format(date);
  } catch {
    return date.toLocaleString();
  }
}

class EventRemindersStore {
  private events = new Map<string, TrackedEvent>();
  private timers = new Map<string, number>();
  private shown = new Set<string>();
  private shownOrder: string[] = [];
  private openHandler: ((conversationId: string, messageId: string) => void) | null = null;

  /** Клик по уведомлению: открыть беседу и подсветить событие. */
  setOpenHandler(handler: ((conversationId: string, messageId: string) => void) | null): void {
    this.openHandler = handler;
  }

  /** Синхронизировать одно сообщение: поставить или снять таймер. */
  syncMessage(conversationId: string, message: Message): void {
    if (message.kind !== 'event') return;

    const payload = eventPayloadOf(message);
    if (!payload || message.deleted) {
      this.remove(message.id);
      return;
    }

    const startsAt = payload.starts_at;
    const status = message.attendance?.my_status ?? null;
    const previous = this.events.get(message.id);
    this.events.set(message.id, {
      id: message.id,
      conversationId,
      title: payload.title || FALLBACK_TITLE,
      startsAt,
      status,
    });

    if (status !== 'going' || startsAt <= Date.now()) {
      // Участие отменено или событие уже началось/прошло — таймер не нужен.
      this.clearTimer(message.id);
      return;
    }

    const unchanged =
      previous != null &&
      previous.startsAt === startsAt &&
      previous.title === (payload.title || FALLBACK_TITLE) &&
      previous.status === 'going' &&
      this.timers.has(message.id);
    if (!unchanged) this.schedule(message.id, startsAt);
  }

  /** Полная синхронизация ленты: снимаем таймеры исчезнувших событий. */
  syncMessages(conversationId: string, messages: Message[]): void {
    const seen = new Set<string>();
    for (const message of messages) {
      if (message.kind !== 'event') continue;
      seen.add(message.id);
      this.syncMessage(conversationId, message);
    }

    for (const [id, tracked] of this.events) {
      if (tracked.conversationId === conversationId && !seen.has(id)) this.remove(id);
    }
  }

  /** Сообщение удалено или скрыто — таймер и запись не нужны. */
  remove(messageId: string): void {
    this.clearTimer(messageId);
    this.events.delete(messageId);
  }

  /** Выход из аккаунта/остановка ядра. */
  reset(): void {
    for (const id of this.timers.keys()) window.clearTimeout(this.timers.get(id));
    this.timers.clear();
    this.events.clear();
    this.shown.clear();
    this.shownOrder = [];
  }

  /** WS `event.reminder`: то же уведомление, что дал бы локальный таймер. */
  handleFrame(frame: ReminderFrame | Extract<StreamEvent, { t: 'event.reminder' }>): void {
    if (!frame?.id) return;

    const kind: ReminderKind = frame.kind === 'soon' ? 'soon' : 'start';
    const stored = this.events.get(frame.id);
    const dtoEvent = frame.message ? eventPayloadOfDto(frame.message) : null;

    const title =
      frame.title || dtoEvent?.title || stored?.title || FALLBACK_TITLE;
    const startsAt = frame.starts_at ?? dtoEvent?.starts_at ?? stored?.startsAt ?? 0;
    const conversationId =
      frame.conversation_id ?? frame.message?.conversation_id ?? stored?.conversationId ?? '';

    this.notify(frame.id, kind, title, startsAt, conversationId);
  }

  private schedule(messageId: string, startsAt: number): void {
    this.clearTimer(messageId);

    const tick = (): void => {
      const remaining = startsAt - Date.now();
      if (remaining > 0) {
        this.timers.set(
          messageId,
          window.setTimeout(tick, Math.min(remaining, MAX_TIMEOUT_MS)),
        );
        return;
      }

      this.timers.delete(messageId);
      const tracked = this.events.get(messageId);
      if (!tracked || tracked.status !== 'going') return;
      this.notify(messageId, 'start', tracked.title, tracked.startsAt, tracked.conversationId);
    };

    this.timers.set(
      messageId,
      window.setTimeout(tick, Math.min(Math.max(startsAt - Date.now(), 0), MAX_TIMEOUT_MS)),
    );
  }

  private clearTimer(messageId: string): void {
    const timer = this.timers.get(messageId);
    if (timer !== undefined) window.clearTimeout(timer);
    this.timers.delete(messageId);
  }

  private notify(
    messageId: string,
    kind: ReminderKind,
    title: string,
    startsAt: number,
    conversationId: string,
  ): void {
    const key = `${messageId}:${kind}`;
    if (this.shown.has(key)) return;
    this.remember(key);

    // В фокусе уведомление не нужно: карточка события и так на экране.
    if (focusState.active) return;

    const when = formatWhen(startsAt);
    notifications.notify({
      title: kind === 'soon' ? 'Событие скоро начнётся' : 'Событие начинается',
      body: when ? `${title} — ${when}` : title,
      key,
      onClick:
        conversationId && this.openHandler
          ? () => this.openHandler?.(conversationId, messageId)
          : undefined,
    });
  }

  private remember(key: string): void {
    this.shown.add(key);
    this.shownOrder.push(key);
    while (this.shownOrder.length > SHOWN_LIMIT) {
      const oldest = this.shownOrder.shift();
      if (oldest) this.shown.delete(oldest);
    }
  }
}

export const eventReminders = new EventRemindersStore();
