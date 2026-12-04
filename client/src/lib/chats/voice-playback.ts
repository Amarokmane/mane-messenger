/**
 * M21: один активный голосовой плеер на всё приложение.
 *
 * Компонент сообщает о старте через `claim`: предыдущий плеер получает
 * колбэк паузы. `release` нужен на unmount и на естественном окончании.
 */
let activePause: (() => void) | null = null;

export function claimPlayback(pause: () => void): void {
  if (activePause && activePause !== pause) activePause();
  activePause = pause;
}

export function releasePlayback(pause: () => void): void {
  if (activePause === pause) activePause = null;
}
