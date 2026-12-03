import { FALLBACK_FONTS } from './presets';

interface LocalFontData {
  family: string;
}

interface LocalFontsWindow {
  queryLocalFonts?: () => Promise<LocalFontData[]>;
}

/**
 * Пытается получить системные шрифты через Local Font Access API.
 * Без разрешения/API возвращает стандартный список — интерфейс не ломается.
 */
export async function loadSystemFonts(): Promise<{
  fonts: string[];
  fromSystem: boolean;
  error: string | null;
}> {
  const query = (window as unknown as LocalFontsWindow).queryLocalFonts;

  if (typeof query !== 'function') {
    return { fonts: [...FALLBACK_FONTS], fromSystem: false, error: null };
  }

  try {
    const list = await query.call(window);
    const unique = Array.from(
      new Set(
        list
          .map((font) => font.family?.trim())
          .filter((family): family is string => Boolean(family)),
      ),
    ).sort((a, b) => a.localeCompare(b, 'ru'));

    if (unique.length === 0) {
      return {
        fonts: [...FALLBACK_FONTS],
        fromSystem: false,
        error: 'Система вернула пустой список шрифтов',
      };
    }

    const merged = Array.from(new Set([...unique, ...FALLBACK_FONTS]));
    merged.sort((a, b) => a.localeCompare(b, 'ru'));
    return { fonts: merged, fromSystem: true, error: null };
  } catch (error) {
    return {
      fonts: [...FALLBACK_FONTS],
      fromSystem: false,
      error: error instanceof Error ? error.message : 'Доступ к системным шрифтам запрещён',
    };
  }
}
