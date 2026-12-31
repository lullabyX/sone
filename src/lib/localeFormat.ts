import { toLanguageTag, type LanguageCode } from "../i18n/languages";

let locale = "en-US";
let language: LanguageCode = "en";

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
  const spoken = new Intl.Locale(code).language;
  locale = system.map(toLanguageTag).find((tag) => speaks(tag, spoken)) ?? code;
  language = code;
}

export const formatNumber = (n: number): string => n.toLocaleString(locale);

/** toFixed in the app language: 1234.5 → "1234,5". */
export const formatFixed = (n: number, digits: number): string =>
  n.toLocaleString(locale, {
    minimumFractionDigits: digits,
    maximumFractionDigits: digits,
    useGrouping: false,
  });

/** 50 → "50%", "50 %". Follows the language and not the region, like the
 *  percentages written in the texts. */
export const formatPercent = (n: number): string =>
  (n / 100).toLocaleString(language, { style: "percent" });

/** A sample rate in kHz, without the unit: "48", "44,1". */
export const formatKhz = (hz: number): string =>
  formatFixed(hz / 1000, hz % 1000 === 0 ? 0 : 1);

/** Like formatKhz, but with every decimal: "22,05". */
export const formatExactKhz = (hz: number): string =>
  (hz / 1000).toLocaleString(locale, { useGrouping: false });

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

/** Whole minutes with short units: "26 min", "1 hr 5 min". */
export function formatMinutes(minutes: number): string {
  const short = (n: number, unit: "hour" | "minute") =>
    n.toLocaleString(locale, { style: "unit", unit, unitDisplay: "short" });
  const hours = Math.floor(minutes / 60);
  return hours > 0
    ? `${short(hours, "hour")} ${short(minutes % 60, "minute")}`
    : short(minutes, "minute");
}

/** Without any fields in `opts`, shows the full date and time. */
export const formatDate = (d: Date, opts: Intl.DateTimeFormatOptions): string =>
  d.toLocaleString(locale, opts);

export const formatUpperCase = (text: string): string =>
  text.toLocaleUpperCase(locale);
