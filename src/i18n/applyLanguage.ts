import { invoke } from "@tauri-apps/api/core";
import { emit } from "@tauri-apps/api/event";
import type { createStore } from "jotai";
import i18n from ".";
import { clearPageCache } from "../api/tidal";
import { languagePrefAtom, pagesVersionAtom } from "../atoms/language";
import { resetHomeFeed } from "../hooks/useHomeFeed";
import type { LanguageCode, LanguagePref } from "./languages";
import { LANGUAGE_CHANGED, showLanguage } from "./showLanguage";

type Store = ReturnType<typeof createStore>;

let latest = 0;
/** The language pages are loaded in; null while that is changing. */
let pagesLanguage: LanguageCode | null = null;
let telling: Promise<void> = Promise.resolve();

/** Asks the backend for pages in the language shown. False if a later choice
 *  took over meanwhile. */
async function switchPages(request: number): Promise<boolean> {
  const language = i18n.language as LanguageCode;
  pagesLanguage = null;
  // One at a time, so the backend ends on the last choice.
  telling = telling.then(async () => {
    if (request !== latest) return;
    try {
      await invoke("set_language", { language });
    } catch (err) {
      console.warn("Failed to set the page language:", err);
    }
  });
  await telling;
  if (request !== latest) return false;
  pagesLanguage = language;
  return true;
}

function reloadPages(store: Store): void {
  clearPageCache();
  resetHomeFeed();
  store.set(pagesVersionAtom, (version) => version + 1);
}

/** Shows the app in the preferred language, before its first screen. Returns
 *  the language actually shown. */
export async function applyLanguage(pref: LanguagePref): Promise<LanguageCode> {
  const request = ++latest;
  await showLanguage(pref);
  if (request === latest) await switchPages(request);
  return i18n.language as LanguageCode;
}

/** applyLanguage for an app that may draw before it is done: pages loaded until
 *  then are in English and load again in any other language. */
export async function startLanguage(
  store: Store,
  pref: LanguagePref,
  hasDrawn: () => boolean,
): Promise<void> {
  const applying = applyLanguage(pref);
  const request = latest;
  const shown = await applying;
  if (request === latest && shown !== "en" && hasDrawn()) reloadPages(store);
}

/** Changes the language of the running app and saves the choice. False if the
 *  language couldn't be loaded, so nothing changed. */
export async function switchLanguage(
  store: Store,
  pref: LanguagePref,
): Promise<boolean> {
  const request = ++latest;
  const shown = await showLanguage(pref);
  if (request !== latest) return true;
  if (shown) {
    store.set(languagePrefAtom, pref);
    emit(LANGUAGE_CHANGED, pref).catch((err) =>
      console.warn("Failed to tell the other windows:", err),
    );
  }
  // Also when nothing loaded: the switch before this one may not have got here.
  if (pagesLanguage !== i18n.language && (await switchPages(request))) {
    reloadPages(store);
  }
  return shown;
}
