const DAY_MS = 86_400_000;

/** Допустимая дата или null: защита от undefined/NaN из старых кэшей и IPC. */
function validDate(ms: number | null | undefined): Date | null {
  if (ms === null || ms === undefined) return null;
  const value = typeof ms === 'number' ? ms : Number(ms);
  if (!Number.isFinite(value)) return null;
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? null : date;
}

function startOfDay(date: Date): number {
  return new Date(date.getFullYear(), date.getMonth(), date.getDate()).getTime();
}

/** Локальное время машины: ЧЧ:ММ. */
export function formatTime(ms: number): string {
  const date = validDate(ms);
  if (!date) return '';
  return date.toLocaleTimeString('ru-RU', {
    hour: '2-digit',
    minute: '2-digit',
  });
}

/** «Сегодня», «Вчера» или «2 декабря». */
export function formatDay(ms: number, now = Date.now()): string {
  const date = validDate(ms);
  if (!date) return '';
  const diff = Math.round((startOfDay(new Date(now)) - startOfDay(date)) / DAY_MS);

  if (diff === 0) return 'Сегодня';
  if (diff === 1) return 'Вчера';

  return date.toLocaleDateString('ru-RU', { day: 'numeric', month: 'long' });
}

/** Ключ календарного дня для группировки сообщений. */
export function dayKey(ms: number): number {
  return startOfDay(validDate(ms) ?? new Date());
}

/**
 * Присутствие собеседника: «в сети» или когда был(а) в последний раз.
 * Время локальное для машины, формат ru-RU; `ms` — unix-мс UTC.
 */
export function formatLastSeen(ms: number | null | undefined, online: boolean): string {
  if (online) return 'в сети';
  const date = validDate(ms);
  if (!date) return 'был(а) недавно';

  const time = formatTime(ms as number);
  const diff = Math.round((startOfDay(new Date()) - startOfDay(date)) / DAY_MS);

  if (diff === 0) return `был(а) в ${time}`;
  if (diff === 1) return `был(а) вчера в ${time}`;

  const day = String(date.getDate()).padStart(2, '0');
  const month = String(date.getMonth() + 1).padStart(2, '0');
  return `был(а) ${day}.${month} в ${time}`;
}

/** Дата без времени: ДД.ММ.ГГГГ. */
export function formatDate(ms: number): string {
  const date = validDate(ms);
  if (!date) return '';
  return date.toLocaleDateString('ru-RU', {
    day: '2-digit',
    month: '2-digit',
    year: 'numeric',
  });
}

const MONTHS_GENITIVE = [
  'января',
  'февраля',
  'марта',
  'апреля',
  'мая',
  'июня',
  'июля',
  'августа',
  'сентября',
  'октября',
  'ноября',
  'декабря',
];

/** «марта 2024» — для фразы «В Mane Messenger с …». */
export function formatMonthYear(ms: number): string {
  const date = validDate(ms);
  if (!date) return '';
  return `${MONTHS_GENITIVE[date.getMonth()]} ${date.getFullYear()}`;
}
