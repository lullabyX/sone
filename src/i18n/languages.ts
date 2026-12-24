export type LanguageCode =
  | "en"
  | "de"
  | "es"
  | "pt-BR"
  | "pl"
  | "fr"
  | "it"
  | "sv";

export type LanguagePref = "system" | LanguageCode;

export const LANGUAGES: readonly { code: LanguageCode; name: string }[] = [
  { code: "en", name: "English" },
  { code: "de", name: "Deutsch" },
  { code: "es", name: "Español" },
  { code: "pt-BR", name: "Português (Brasil)" },
  { code: "pl", name: "Polski" },
  { code: "fr", name: "Français" },
  { code: "it", name: "Italiano" },
  { code: "sv", name: "Svenska" },
];

export const LANGUAGE_KEY = "sone.language.v1";

const baseOf = (tag: string) => tag.split("-")[0];

/** "es_AR.UTF-8" → "es-AR" */
export const toLanguageTag = (systemLocale: string) =>
  systemLocale.replace(/[.@].*$/, "").replace(/_/g, "-");

/** Picks the first system locale (e.g. "es_AR.UTF-8") we have a language for. */
export function matchLanguage(
  candidates: string[],
  available: readonly LanguageCode[],
): LanguageCode {
  for (const candidate of candidates) {
    const tag = toLanguageTag(candidate).toLowerCase();
    const match =
      available.find((code) => code.toLowerCase() === tag) ??
      available.find((code) => baseOf(code) === baseOf(tag));
    if (match) return match;
  }
  return "en";
}

export function readLanguagePref(): LanguagePref {
  try {
    const stored: unknown = JSON.parse(
      localStorage.getItem(LANGUAGE_KEY) ?? "null",
    );
    return LANGUAGES.find((l) => l.code === stored)?.code ?? "system";
  } catch {
    return "system";
  }
}
