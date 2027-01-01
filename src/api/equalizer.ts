import { invoke } from "@tauri-apps/api/core";
import i18n from "../i18n";

export type Shape = "peak" | "lowShelf" | "highShelf";

export interface Band {
  shape: Shape;
  freq: number;
  gain: number;
  q: number;
}

/** Gains in dB of the five dots, from Deep to Air. */
export type Taste = [number, number, number, number, number];

export interface Credit {
  maker: string;
  measuredBy: string | null;
  link: string | null;
  viaOpra: boolean;
}

export interface Preset {
  id: string;
  kind: "headphones" | "own";
  /** Empty when nobody named it; `unnamed` then says which name to show. */
  name: string;
  unnamed: "myPreset" | "customCorrection" | null;
  version: string | null;
  credit: Credit | null;
  /** Whether there are others for the same headphones; null if unknown. */
  hasOtherVersions: boolean | null;
  basedOn: string | null;
  bands: Band[];
  /** What "Undo all edits" returns to; empty when started from nothing. */
  original: Band[];
  taste: Taste | null;
  /** Only being tried in "Other versions". */
  trial: boolean;
}

interface OutputId {
  key: string;
  /** Empty for the key "default". */
  name: string;
}

export interface OutputView extends OutputId {
  /** Empty while the output isn't known; nothing can be changed then. */
  key: string;
  on: boolean;
  taste: Taste;
  tasteMoved: boolean;
  preset: string | null;
  alsoUsedOn: OutputId[];
}

export interface EqState {
  /** Counts the states: the highest one is the newest. */
  rev: number;
  status: "ready" | "bitPerfect" | "afterTrack";
  current: OutputView;
  /** An exclusive output waiting for the next track. */
  next: OutputView | null;
  presets: Preset[];
  /** The sound playing now is changed by the equalizer. */
  changing: boolean;
  /** Above 0 whenever the equalizer is on and not flat, also when nothing plays. */
  quieterDb: number;
  canHold: boolean;
  delayMs: number;
  canTellOutputs: boolean;
  sharedPorts: boolean;
  /** The last changes aren't in the file yet, as it couldn't be written. */
  saveFailed: boolean;
  /** What was wrong with the file when SONE started. */
  fileProblem: FileProblem | null;
  /** Something was changed since. Always false without a `fileProblem`. */
  changedDespiteProblem: boolean;
  /** The newest thing that could be undone, and all that still can. */
  undo: { newest: UndoToken; works: UndoToken[] };
}

export type FileProblem =
  | { kind: "newer" | "unreadable" }
  /** It was damaged and is now called `name`. */
  | { kind: "setAside"; name: string };

export interface Version {
  id: string;
  label: string;
  credit: Credit;
  reduced: boolean;
}

/** The strings are ids of versions. */
export type Choice =
  | { use: string }
  | { ask: { options: Version[]; notSure: string } };

export interface ModelHit {
  id: string;
  name: string;
  /** Who made its presets, the best one's maker first. */
  makers: string[];
}

export interface FoundModel {
  model: { id: string; name: string; versions: Version[] };
  choice: Choice;
  /** There may be more versions, as a list is missing. */
  incomplete: boolean;
}

export type UndoToken = number;
export type Toggled = "on" | "off" | "bitPerfect";

/** `watch` starts following the output, so only for when someone looks. */
export const eqGetState = (watch: boolean) =>
  invoke<EqState>("eq_get_state", { watch });
export const eqSetOn = (output: string, on: boolean) =>
  invoke<void>("eq_set_on", { output, on });
export const eqSetTaste = (output: string, taste: Taste) =>
  invoke<void>("eq_set_taste", { output, taste });
export const eqResetTaste = (output: string) =>
  invoke<UndoToken>("eq_reset_taste", { output });
export const eqHold = (output: string, on: boolean) =>
  invoke<void>("eq_hold", { output, on });
export const eqUsePreset = (output: string, id: string | null) =>
  invoke<UndoToken>("eq_use_preset", { output, id });
/** The same, but the dots stay. */
export const eqResumePreset = (output: string, id: string | null) =>
  invoke<void>("eq_resume_preset", { output, id });
/** With `retry` it asks again for what couldn't be loaded, and waits for it. */
export const eqLoadLists = (retry = false) =>
  invoke<{ incomplete: boolean }>("eq_load_lists", { retry });
export const eqSearch = (query: string) =>
  invoke<ModelHit[]>("eq_search", { query });
export const eqModel = (modelId: string) =>
  invoke<FoundModel>("eq_model", { modelId });
/** The headphones of a saved preset. */
export const eqModelOf = (presetId: string) =>
  invoke<FoundModel>("eq_model_of", { presetId });
export const eqPick = (output: string, versionId: string, trial: boolean) =>
  invoke<boolean>("eq_pick", { output, versionId, trial });
export const eqEndTrial = () => invoke<void>("eq_end_trial");
export const eqPaste = (output: string, name: string, text: string) =>
  invoke<void>("eq_paste", { output, name, text });
/** The id of the new preset. */
export const eqSaveOwn = (
  output: string,
  preset: string | null,
  name: string,
) => invoke<string>("eq_save_own", { output, preset, name });
export const eqUpdateOwn = (output: string) =>
  invoke<void>("eq_update_own", { output });
/** Edits `preset`, or a new one without it, and gives its id. Null if the
 *  output uses another one by now; nothing changes then. */
export const eqEditBands = (
  output: string,
  preset: string | null,
  bands: Band[],
) => invoke<string | null>("eq_edit_bands", { output, preset, bands });
export const eqUndoEdits = (id: string) =>
  invoke<UndoToken>("eq_undo_edits", { id });
export const eqRename = (id: string, name: string) =>
  invoke<void>("eq_rename", { id, name });
/** What presets without a name of their own are called now. */
export const eqSetDefaultNames = (
  names: Record<NonNullable<Preset["unnamed"]>, string>,
) => invoke<void>("eq_set_default_names", { names });
export const eqRemove = (id: string) => invoke<UndoToken>("eq_remove", { id });
export const eqUndo = (token: UndoToken) =>
  invoke<boolean>("eq_undo", { token });
export const eqToggle = () => invoke<Toggled>("eq_toggle");

/** The text for a failed command. Tauri's own errors are plain English
 *  strings, so they get the general one. */
export function eqErrorText(err: unknown): string {
  const { kind, ...details } = (err ?? {}) as Record<string, unknown>;
  // AutoEq has this text beside the right one.
  if (kind === "unreadableLine" && /^graphiceq/i.test(String(details.text)))
    return i18n.t("player:equalizer.paste.graphicEq", details);
  const key = `errors:equalizer.${String(kind)}`;
  return typeof kind === "string" && i18n.exists(key, { returnObjects: false })
    ? i18n.t(key as "errors:unexpected", details)
    : i18n.t("errors:unexpected");
}
