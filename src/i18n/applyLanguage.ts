import { invoke } from "@tauri-apps/api/core";
import i18n, { AVAILABLE_LANGUAGES, loadLanguage } from ".";
import {
  matchLanguage,
  type LanguageCode,
  type LanguagePref,
} from "./languages";

let latest = 0;

async function systemLanguage(): Promise<LanguageCode> {
  try {
    const languages = await invoke<string[]>("get_system_languages");
    return matchLanguage(languages, AVAILABLE_LANGUAGES);
  } catch (err) {
    console.warn("Failed to read the system language:", err);
    return "en";
  }
}

/** Shows the app in the preferred language and asks the backend for pages in
 *  it. Returns the language actually shown. */
export async function applyLanguage(pref: LanguagePref): Promise<LanguageCode> {
  const request = ++latest;
  const code = pref === "system" ? await systemLanguage() : pref;
  if (request === latest) await loadLanguage(code);

  const language = i18n.language as LanguageCode;
  if (request !== latest) return language;
  try {
    await invoke("set_language", { language });
  } catch (err) {
    console.warn("Failed to set the page language:", err);
  }
  return language;
}
