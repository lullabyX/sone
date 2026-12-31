/// <reference lib="es2022.intl" />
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

/** `name`, or with the first number that no other own preset has. The backend
 *  numbers names the same way if one is taken after all. */
export function freeName(name: string, presets: Preset[]): string {
  const own = presets.filter((p) => p.kind === "own");
  const taken = new Set(own.map((p) => presetName(p).trim().toLowerCase()));
  let free = name;
  for (let n = 2; taken.has(free.toLowerCase()); n++) free = `${name} ${n}`;
  return free;
}

export const outputName = ({ key, name }: Pick<OutputView, "key" | "name">) =>
  key === "default" ? i18n.t("player:equalizer.defaultOutput") : name;

/** 3.5 → "+3.5 dB" */
export const formatGain = (db: number) =>
  `${db > 0 ? "+" : ""}${formatFixed(db, 1)} dB`;

/** A version's label without what its credit says already, with the dot that
 *  the texts around it have between their parts. */
export function versionDetail(
  label: string | null,
  credit: Credit | null,
): string | null {
  const { maker, measuredBy } = credit ?? {};
  if (!label || label === maker || label === measuredBy) return null;
  const said = [`${measuredBy} • `, `${measuredBy}/`];
  const prefix = said.find((p) => label.startsWith(p)) ?? "";
  return label.slice(prefix.length).replace(/ • /g, " · ");
}

/** What the card of the preset in use says under its name. The device it was
 *  measured on tells versions apart in a list, and means little on its own. */
export function cardDetail(
  label: string | null,
  credit: Credit | null,
): string | null {
  const { measuredBy } = credit ?? {};
  const isDevice = !!measuredBy && !!label?.startsWith(`${measuredBy} • `);
  return isDevice ? null : versionDetail(label, credit);
}

/** "Harman Target • pleather earpads" → "Pleather earpads": what people can
 *  tell from their headphones, without the target. */
export function optionName(label: string): string {
  const [target, ...rest] = label.split(" • ");
  const name = (rest.join(", ") || target).replace(/ _ /g, ", ");
  return name.charAt(0).toUpperCase() + name.slice(1);
}

/** What tells a preset apart from another one with the same name, for where
 *  only text can be shown. Says the same as its row in the panel. */
export function presetDetail(preset: Preset): string {
  const { kind, version, credit, basedOn } = preset;
  if (!credit && kind === "own")
    return basedOn
      ? i18n.t("player:equalizer.credit.basedOn", { name: basedOn })
      : i18n.t("player:equalizer.ownPreset");
  return [
    isEdited(preset) && i18n.t("player:equalizer.credit.edited"),
    kind === "headphones" && versionDetail(version, credit),
    credit && creditText(credit, kind === "own" ? basedOn : null),
  ]
    .filter(Boolean)
    .join(" · ");
}

/** The sentence `CreditLine` shows, without its links. */
function creditText(credit: Credit, basedOn: string | null): string {
  const { maker, measuredBy, viaOpra } = credit;
  const sentence = basedOn
    ? measuredBy
      ? "basedOnMeasured"
      : "basedOnMaker"
    : measuredBy
      ? "measured"
      : "maker";
  const text = i18n
    .t(`player:equalizer.credit.${sentence}`, {
      maker,
      person: measuredBy,
      name: basedOn,
    })
    .replace(/<\/?maker>/g, "");
  const via = i18n.t("player:equalizer.credit.viaOpra");
  return viaOpra ? `${text} ${via.replace(/<\/?opra>/g, "")}` : text;
}

const isChanged = ({ bands, original }: Preset) =>
  JSON.stringify(bands) !== JSON.stringify(original);

/** Someone changed the adjustments of a headphone preset. */
export const isEdited = (preset: Preset) =>
  preset.kind === "headphones" && isChanged(preset);

/** There are earlier adjustments to go back to. */
export const canUndoEdits = (preset: Preset) =>
  preset.original.length > 0 && isChanged(preset);

/** Not all of a headphone preset's adjustments may be left. */
export const hasCorrection = (preset: Preset | null) =>
  preset !== null && (preset.kind === "headphones" || preset.bands.length > 0);

/** Not longer than `max` characters, as people count them where the web view
 *  can tell. */
export function shorten(text: string, max: number): string {
  const characters =
    "Segmenter" in Intl
      ? Array.from(new Intl.Segmenter().segment(text), (c) => c.segment)
      : Array.from(text);
  return characters.length > max
    ? `${characters.slice(0, max).join("").trimEnd()}…`
    : text;
}
