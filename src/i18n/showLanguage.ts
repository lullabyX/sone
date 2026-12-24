import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import i18n, { AVAILABLE_LANGUAGES, loadLanguage } from ".";
import { setFormatLocale } from "../lib/localeFormat";
import {
  matchLanguage,
  readLanguagePref,
  type LanguageCode,
  type LanguagePref,
} from "./languages";

export const LANGUAGE_CHANGED = "language-changed";

let latest = 0;
let systemLanguages: string[] = [];

const formatIn = (language: string) =>
  setFormatLocale(language as LanguageCode, systemLanguages);

// Registered before any component mounts, so it runs before they re-render.
i18n.on("languageChanged", formatIn);

async function readSystemLanguages(): Promise<string[]> {
  try {
    return await invoke<string[]>("get_system_languages");
  } catch (err) {
    console.warn("Failed to read the system language:", err);
    return [];
  }
}

/** Shows this window in the preferred language. False if that couldn't be
 *  loaded, so the window keeps the language it had. */
export async function showLanguage(pref: LanguagePref): Promise<boolean> {
  const request = ++latest;
  const system = await readSystemLanguages();
  if (request !== latest) return true;
  systemLanguages = system;
  formatIn(i18n.language);
  return loadLanguage(
    pref === "system" ? matchLanguage(system, AVAILABLE_LANGUAGES) : pref,
  );
}

/** For every window but the main one: shows the saved language, then whatever
 *  the main window changes to. */
export async function followLanguage(): Promise<void> {
  let showing: Promise<boolean> | undefined;
  await listen<LanguagePref>(LANGUAGE_CHANGED, ({ payload }) => {
    showing = showLanguage(payload);
  }).catch((err) => console.warn("Failed to follow the language:", err));
  // What the main window said is newer than what was saved.
  showing ??= showLanguage(readLanguagePref());
  await showing;
}
