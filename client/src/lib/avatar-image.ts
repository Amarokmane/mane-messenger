/**
 * Подготовка аватара к загрузке: уменьшение до 512×512 и перекодирование
 * в JPEG 0.85 или PNG (если исходник с прозрачностью).
 *
 * Меньшие картинки не пережимаются — уходят как есть.
 * Итог всегда ≤ 2 МБ.
 */
export const AVATAR_TYPES = ['image/png', 'image/jpeg'];
export const MAX_AVATAR_BYTES = 2 * 1024 * 1024;

const MAX_DIMENSION = 512;
const JPEG_QUALITY = 0.85;

export interface PreparedAvatar {
  blob: Blob;
  type: string;
}

export type AvatarResult = PreparedAvatar | { error: string };

function hasAlpha(type: string): boolean {
  return type === 'image/png';
}

async function decode(file: File): Promise<ImageBitmap | HTMLImageElement | null> {
  try {
    if (typeof createImageBitmap === 'function') return await createImageBitmap(file);
  } catch {
    // Ниже — запасной путь через <img>.
  }

  const url = URL.createObjectURL(file);

  try {
    const image = new Image();
    image.src = url;
    await image.decode();
    return image;
  } catch {
    return null;
  } finally {
    URL.revokeObjectURL(url);
  }
}

function dimensions(source: ImageBitmap | HTMLImageElement): { width: number; height: number } {
  if (source instanceof HTMLImageElement) {
    return { width: source.naturalWidth, height: source.naturalHeight };
  }

  return { width: source.width, height: source.height };
}

function toBlob(canvas: HTMLCanvasElement, type: string): Promise<Blob | null> {
  return new Promise((resolve) => {
    canvas.toBlob((blob) => resolve(blob), type, type === 'image/jpeg' ? JPEG_QUALITY : undefined);
  });
}

export async function prepareAvatar(file: File): Promise<AvatarResult> {
  if (!AVATAR_TYPES.includes(file.type)) {
    return { error: 'Нужен PNG или JPEG.' };
  }

  const source = await decode(file);
  if (!source) return { error: 'Не удалось прочитать изображение.' };

  const { width, height } = dimensions(source);

  if (width <= 0 || height <= 0) {
    return { error: 'Не удалось прочитать изображение.' };
  }

  // Маленькую картинку не трогаем: пережатие только испортит качество.
  if (width <= MAX_DIMENSION && height <= MAX_DIMENSION) {
    if (file.size > MAX_AVATAR_BYTES) return { error: 'Файл больше 2 МБ.' };
    return { blob: file, type: file.type };
  }

  const scale = Math.min(MAX_DIMENSION / width, MAX_DIMENSION / height);
  const targetWidth = Math.max(1, Math.round(width * scale));
  const targetHeight = Math.max(1, Math.round(height * scale));

  const canvas = document.createElement('canvas');
  canvas.width = targetWidth;
  canvas.height = targetHeight;

  const context = canvas.getContext('2d');
  if (!context) return { error: 'Не удалось обработать изображение.' };

  context.imageSmoothingEnabled = true;
  context.imageSmoothingQuality = 'high';

  const keepAlpha = hasAlpha(file.type);

  if (!keepAlpha) {
    // У JPEG нет альфы: прозрачные углы без заливки станут чёрными.
    context.fillStyle = '#ffffff';
    context.fillRect(0, 0, targetWidth, targetHeight);
  }

  context.drawImage(source, 0, 0, targetWidth, targetHeight);

  let blob = await toBlob(canvas, keepAlpha ? 'image/png' : 'image/jpeg');

  // PNG с прозрачностью иногда тяжелее лимита — тогда жертвуем альфой.
  if (blob && blob.size > MAX_AVATAR_BYTES && keepAlpha) {
    blob = await toBlob(canvas, 'image/jpeg');
  }

  if (!blob) return { error: 'Не удалось обработать изображение.' };
  if (blob.size > MAX_AVATAR_BYTES) return { error: 'Файл больше 2 МБ даже после сжатия.' };

  return { blob, type: blob.type };
}
