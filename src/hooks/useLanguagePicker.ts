import { useAtomValue, useStore } from "jotai";
import { useTranslation } from "react-i18next";
import { languagePrefAtom } from "../atoms/language";
import { useToast } from "../contexts/ToastContext";
import i18n, { AVAILABLE_LANGUAGES } from "../i18n";
import { switchLanguage } from "../i18n/applyLanguage";
import { LANGUAGES, type LanguagePref } from "../i18n/languages";

/** The languages to choose from, none while there is only one. */
export function useLanguagePicker() {
  const { t } = useTranslation("settings");
  const store = useStore();
  const { showToast } = useToast();
  const selected = useAtomValue(languagePrefAtom);

  const languages = LANGUAGES.filter(({ code }) =>
    AVAILABLE_LANGUAGES.includes(code),
  );
  const options: { pref: LanguagePref; name: string }[] =
    languages.length > 1
      ? [
          { pref: "system", name: t("language.systemDefault") },
          ...languages.map(({ code, name }) => ({ pref: code, name })),
        ]
      : [];

  const choose = async (pref: LanguagePref) => {
    if (!(await switchLanguage(store, pref))) {
      showToast(i18n.t("settings:language.changeFailed"), "error");
    }
  };

  return { options, selected, choose };
}
