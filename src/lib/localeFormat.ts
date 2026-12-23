import { toLanguageTag, type LanguageCode } from "../i18n/languages";

let locale = "en-US";

function speaks(tag: string, language: string): boolean {
  try {
    const parsed = new Intl.Locale(tag);
    return parsed.language === language && parsed.region !== undefined;
  } catch {
    return false;
  }
}

/** Formats in the app language, the way the user's own region does when one of
 *  their system locales (e.g. "es_AR.UTF-8") is in that language. */
export function setFormatLocale(code: LanguageCode, system: string[]): void {
  const { language } = new Intl.Locale(code);
  locale =
    system.map(toLanguageTag).find((tag) => speaks(tag, language)) ?? code;
}

export const formatNumber = (n: number): string => n.toLocaleString(locale);

/** For a text with a shortened number, like "{{formatted}} fans". `count` picks
 *  the plural form that goes with what is shown: "1,2 M" takes the one for exact
 *  millions ("1,2 M de fans"). */
export function compactCount(n: number): { count: number; formatted: string } {
  const parts = new Intl.NumberFormat(locale, {
    notation: "compact",
    maximumFractionDigits: 1,
  }).formatToParts(n);
  const isShortened = parts.some((part) => part.type === "compact");
  return {
    count: isShortened ? Math.min(Math.round(n / 100) * 100, 1_000_000) : n,
    formatted: parts.map((part) => part.value).join(""),
  };
}

/** Without any fields in `opts`, shows the full date and time. */
export const formatDate = (d: Date, opts: Intl.DateTimeFormatOptions): string =>
  d.toLocaleString(locale, opts);

export const formatUpperCase = (text: string): string =>
  text.toLocaleUpperCase(locale);
