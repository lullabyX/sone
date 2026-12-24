import i18n from "../../i18n";
import type { Credit, OutputView, Preset } from "../../api/equalizer";
import { formatFixed } from "../../lib/localeFormat";

// Components that call these need `useTranslation`, to follow the language.

export function presetName({
  name,
  unnamed,
}: Pick<Preset, "name" | "unnamed">): string {
  return unnamed ? i18n.t(`player:equalizer.unnamed.${unnamed}`) : name;
}

export const outputName = ({ key, name }: Pick<OutputView, "key" | "name">) =>
  key === "default" ? i18n.t("player:equalizer.defaultOutput") : name;

/** 3.5 → "+3.5 dB" */
export const formatGain = (db: number) =>
  `${db > 0 ? "+" : ""}${formatFixed(db, 1)} dB`;

/** A version's label without what its credit says already. */
export function versionDetail(
  label: string | null,
  credit: Credit | null,
): string | null {
  const { maker, measuredBy } = credit ?? {};
  if (!label || label === maker || label === measuredBy) return null;
  const said = [`${measuredBy} • `, `${measuredBy}/`];
  const prefix = said.find((p) => label.startsWith(p)) ?? "";
  return label.slice(prefix.length);
}

/** "Harman Target • pleather earpads" → "Pleather earpads": what people can
 *  tell from their headphones, without the target. */
export function optionName(label: string): string {
  const [target, ...rest] = label.split(" • ");
  const name = (rest.join(", ") || target).replace(/ _ /g, ", ");
  return name.charAt(0).toUpperCase() + name.slice(1);
}

const isChanged = ({ bands, original }: Preset) =>
  JSON.stringify(bands) !== JSON.stringify(original);

/** Someone changed the adjustments of a headphone preset. */
export const isEdited = (preset: Preset) =>
  preset.kind === "headphones" && isChanged(preset);

/** There are earlier adjustments to go back to. */
export const canUndoEdits = (preset: Preset) =>
  preset.original.length > 0 && isChanged(preset);
