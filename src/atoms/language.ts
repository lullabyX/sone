import { atom } from "jotai";
import { atomWithStorage, createJSONStorage } from "jotai/utils";
import {
  LANGUAGE_KEY,
  readLanguagePref,
  type LanguagePref,
} from "../i18n/languages";

export const languagePrefAtom = atomWithStorage<LanguagePref>(
  LANGUAGE_KEY,
  "system",
  { ...createJSONStorage<LanguagePref>(), getItem: readLanguagePref },
  { getOnInit: true },
);

/** Goes up when the language changes and pages must load again. */
export const pagesVersionAtom = atom(0);
