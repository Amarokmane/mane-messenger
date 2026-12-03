import type { AppErrorBody } from '../types';

/** «02.12.2026, 14:05»; `null`/`0` → «—». */
export function formatDateTime(ms: number | null | undefined): string {
  if (!ms) return '—';
  return new Date(ms).toLocaleString('ru-RU', {
    day: '2-digit',
    month: '2-digit',
    year: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  });
}

/** Первые 6 символов ULID. */
export function shortId(id: string | null | undefined): string {
  return id ? id.slice(0, 6) : '—';
}

/** Байты → Б / КБ / МБ / ГБ с одним знаком после запятой. */
export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return '—';
  if (bytes < 1024) return `${Math.round(bytes)} Б`;

  const units = ['КБ', 'МБ', 'ГБ', 'ТБ'];
  let value = bytes / 1024;
  let unit = 0;

  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }

  const rounded = value >= 100 ? Math.round(value) : Math.round(value * 10) / 10;
  return `${rounded.toLocaleString('ru-RU')} ${units[unit]}`;
}

/** Доля `part` от `total` → «42%»; некорректный итог → «—». */
export function formatPercent(part: number, total: number): string {
  if (!Number.isFinite(part) || !Number.isFinite(total) || part < 0 || total <= 0) return '—';

  const percent = (part / total) * 100;
  const rounded = percent >= 10 ? Math.round(percent) : Math.round(percent * 10) / 10;
  return `${rounded.toLocaleString('ru-RU')}%`;
}

/** Секунды → «3 д 4 ч» / «5 ч 12 мин» / «8 мин». */
export function formatUptime(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds < 0) return '—';

  const total = Math.floor(seconds);
  const days = Math.floor(total / 86_400);
  const hours = Math.floor((total % 86_400) / 3_600);
  const minutes = Math.floor((total % 3_600) / 60);

  if (days > 0) return `${days} д ${hours} ч`;
  if (hours > 0) return `${hours} ч ${minutes} мин`;
  return `${minutes} мин`;
}

/** Ошибки админ-действий: коды контракта → текст. */
export function adminErrorText(error: AppErrorBody | null): string {
  if (!error) return '';

  switch (error.code) {
    case 'confirm_required':
      return 'Неверный пароль администратора';
    case 'validation_failed':
      return error.message && error.message !== 'validation failed'
        ? error.message
        : 'Проверьте введённые данные';
    case 'forbidden':
      return 'Действие отклонено';
    case 'not_found':
      return 'Запись не найдена';
    case 'unauthenticated':
      return 'Сессия истекла — войдите заново';
    default:
      return error.message || 'Ошибка запроса';
  }
}

export function plural(count: number, one: string, few: string, many: string): string {
  const mod10 = count % 10;
  const mod100 = count % 100;
  if (mod10 === 1 && mod100 !== 11) return one;
  if (mod10 >= 2 && mod10 <= 4 && (mod100 < 12 || mod100 > 14)) return few;
  return many;
}
