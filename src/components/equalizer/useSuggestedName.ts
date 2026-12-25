import { useAtomValue } from "jotai";
import { useTranslation } from "react-i18next";
import type { Preset } from "../../api/equalizer";
import { shownEqStateAtom } from "../../atoms/equalizer";
import { freeName } from "./eqText";

/** The name that is offered for a new preset. */
export function useSuggestedName(unnamed: NonNullable<Preset["unnamed"]>) {
  const { t } = useTranslation("player");
  const presets = useAtomValue(shownEqStateAtom)?.presets ?? [];
  const usual = t(`equalizer.unnamed.${unnamed}`);
  return {
    suggested: freeName(usual, presets),
    /** Without a name it is called the same, but in any language. */
    toSend: (name: string) => (name === usual ? "" : name),
  };
}
