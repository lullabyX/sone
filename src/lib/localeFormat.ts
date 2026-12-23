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

export const formatCompact = (n: number): string =>
  n.toLocaleString(locale, { notation: "compact", maximumFractionDigits: 1 });

/** Without any fields in `opts`, shows the full date and time. */
export const formatDate = (d: Date, opts: Intl.DateTimeFormatOptions): string =>
  d.toLocaleString(locale, opts);

export const formatUpperCase = (text: string): string =>
  text.toLocaleUpperCase(locale);
