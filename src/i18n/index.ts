import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import { formatNumber } from "../lib/localeFormat";
import { LANGUAGES, type LanguageCode } from "./languages";
import auth from "./locales/en/auth.json";
import browse from "./locales/en/browse.json";
import common from "./locales/en/common.json";
import errors from "./locales/en/errors.json";
import library from "./locales/en/library.json";
import menus from "./locales/en/menus.json";
import player from "./locales/en/player.json";
import settings from "./locales/en/settings.json";
import tv from "./locales/en/tv.json";

export const english = {
  common,
  auth,
  browse,
  library,
  menus,
  player,
  settings,
  tv,
  errors,
};

export const localeFiles = import.meta.glob<Record<string, unknown>>(
  ["./locales/*/*.json", "!./locales/en/*.json"],
  { import: "default" },
);

const filesFor = (code: LanguageCode) =>
  Object.entries(localeFiles).filter(([path]) =>
    path.startsWith(`./locales/${code}/`),
  );

export const AVAILABLE_LANGUAGES: LanguageCode[] = LANGUAGES.map(
  (l) => l.code,
).filter((code) => code === "en" || filesFor(code).length > 0);

void i18n.use(initReactI18next).init({
  lng: "en",
  fallbackLng: "en",
  resources: { en: english },
  ns: Object.keys(english),
  defaultNS: "common",
  returnNull: false,
  interpolation: { escapeValue: false },
});
// "{{count, number}}" follows the user's region, like every other number.
i18n.services.formatter?.add("number", formatNumber);

let requested: LanguageCode = "en";
/** Languages with a file that couldn't be loaded, to try again. */
const incomplete = new Set<LanguageCode>();

/** False if there is nothing to show in that language. */
async function loadFiles(code: LanguageCode): Promise<boolean> {
  incomplete.delete(code);
  const loaded = await Promise.all(
    filesFor(code).map(async ([path, load]) => {
      try {
        const namespace = path.slice(
          path.lastIndexOf("/") + 1,
          -".json".length,
        );
        i18n.addResourceBundle(code, namespace, await load());
        return true;
      } catch (err) {
        console.warn(`Failed to load ${path}:`, err);
        incomplete.add(code);
        return false;
      }
    }),
  );
  return loaded.includes(true);
}

/** Switches this window's language, unless a later call asked for another one
 *  meanwhile. A text that can't be loaded shows in English; if none can, the
 *  language stays and the result is false. */
export async function loadLanguage(code: LanguageCode): Promise<boolean> {
  requested = code;
  if (code !== i18n.language || incomplete.has(code)) {
    if (code !== "en" && !(await loadFiles(code))) return false;
    if (requested !== code) return true;
    await i18n.changeLanguage(code);
  }
  document.documentElement.lang = i18n.language;
  return true;
}

export default i18n;
