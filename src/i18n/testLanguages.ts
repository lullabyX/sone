import { AVAILABLE_LANGUAGES, english, localeFiles } from ".";
import type { LanguageCode } from "./languages";

type Texts = Record<string, unknown>;
type Files = Partial<
  Record<keyof typeof english, Texts | (() => Promise<Texts>)>
>;

/** Replaces the languages besides English that the app has files for. */
export function setTestLanguages(
  languages: Partial<Record<LanguageCode, Files>>,
): void {
  for (const path of Object.keys(localeFiles)) delete localeFiles[path];
  for (const [code, files] of Object.entries(languages)) {
    for (const [area, texts] of Object.entries(files)) {
      localeFiles[`./locales/${code}/${area}.json`] =
        typeof texts === "function"
          ? (texts as () => Promise<Texts>)
          : async () => texts;
    }
  }
  const codes = Object.keys(languages) as LanguageCode[];
  AVAILABLE_LANGUAGES.splice(0, Infinity, "en", ...codes);
}
