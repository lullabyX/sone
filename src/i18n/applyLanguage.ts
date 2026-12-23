import { invoke } from "@tauri-apps/api/core";
import i18n, { AVAILABLE_LANGUAGES, loadLanguage } from ".";
import { setFormatLocale } from "../lib/localeFormat";
import {
  matchLanguage,
  type LanguageCode,
  type LanguagePref,
} from "./languages";

let latest = 0;
let systemLanguages: string[] = [];

// Registered before any component mounts, so it runs before they re-render.
i18n.on("languageChanged", (language) =>
  setFormatLocale(language as LanguageCode, systemLanguages),
);

async function readSystemLanguages(): Promise<string[]> {
  try {
    return await invoke<string[]>("get_system_languages");
  } catch (err) {
    console.warn("Failed to read the system language:", err);
    return [];
  }
}

/** Shows the app in the preferred language and asks the backend for pages in
 *  it. Returns the language actually shown. */
export async function applyLanguage(pref: LanguagePref): Promise<LanguageCode> {
  const request = ++latest;
  const system = await readSystemLanguages();
  if (request === latest) {
    systemLanguages = system;
    await loadLanguage(
      pref === "system" ? matchLanguage(system, AVAILABLE_LANGUAGES) : pref,
    );
  }

  const language = i18n.language as LanguageCode;
  if (request !== latest) return language;
  try {
    await invoke("set_language", { language });
  } catch (err) {
    console.warn("Failed to set the page language:", err);
  }
  return language;
}
