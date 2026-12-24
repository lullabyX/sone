import i18n from "../../i18n";
import type { OutputView, Preset } from "../../api/equalizer";
import { formatFixed } from "../../lib/localeFormat";

// Components that call these need `useTranslation`, to follow the language.

export function presetName({ name, unnamed }: Preset): string {
  return unnamed ? i18n.t(`player:equalizer.unnamed.${unnamed}`) : name;
}

export const outputName = ({ key, name }: Pick<OutputView, "key" | "name">) =>
  key === "default" ? i18n.t("player:equalizer.defaultOutput") : name;

/** 3.5 → "+3.5 dB" */
export const formatGain = (db: number) =>
  `${db > 0 ? "+" : ""}${formatFixed(db, 1)} dB`;
