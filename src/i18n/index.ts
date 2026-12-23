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

const localeFiles = import.meta.glob<Record<string, unknown>>(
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

/** Switches the app's language. Anything that can't be loaded shows in English. */
export async function loadLanguage(code: LanguageCode): Promise<void> {
  requested = code;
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
        return false;
      }
    }),
  );
  if (requested !== code) return;

  const language = loaded.includes(true) ? code : "en";
  await i18n.changeLanguage(language);
  document.documentElement.lang = language;
}

export default i18n;
