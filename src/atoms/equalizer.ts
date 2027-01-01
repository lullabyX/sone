import { atom } from "jotai";
import { selectAtom } from "jotai/utils";
import type {
  Band,
  EqState,
  FoundModel,
  OutputView,
  Taste,
  UndoToken,
} from "../api/equalizer";

/** What the backend said last. Null until it has. */
export const eqStateAtom = atom<EqState | null>(null);

/** Takes a state from an event or an answer. They can come in any order. */
export const receiveEqStateAtom = atom(null, (get, set, state: EqState) => {
  const known = get(eqStateAtom);
  if (!known || state.rev > known.rev) set(eqStateAtom, state);
});

export const eqSaveFailedAtom = atom(
  (get) => get(eqStateAtom)?.saveFailed ?? false,
);

export const eqFileProblemAtom = selectAtom(
  eqStateAtom,
  (state) => state?.fileProblem ?? null,
  (a, b) => JSON.stringify(a) === JSON.stringify(b),
);
export const eqChangedDespiteProblemAtom = atom(
  (get) => get(eqStateAtom)?.changedDespiteProblem ?? false,
);
export const isFileProblemToldAtom = atom(false);

/** Whether `token` can't be undone any more. The answer with it can overtake the
 *  state that knows it. */
export const isUndoOverAtom = (token: UndoToken) =>
  atom((get) => {
    const undo = get(eqStateAtom)?.undo;
    return !!undo && undo.newest >= token && !undo.works.includes(token);
  });

/** Output → dots the backend hasn't confirmed yet. */
export const pendingTasteAtom = atom<Record<string, Taste>>({});

/** The output whose dots are being dragged, and what it showed before. */
export const dragAtom = atom<
  (Pick<OutputView, "key" | "taste"> & Pick<EqState, "quieterDb">) | null
>(null);

export interface BandEdit {
  /** Null while there is no preset for them yet. */
  preset: string | null;
  bands: Band[];
  /** During a drag, as it was before; the bands are too. */
  quieterDb: number | null;
}
/** Adjustments the backend hasn't confirmed yet. */
export const bandEditAtom = atom<BandEdit | null>(null);

const withBandsAtom = atom((get) => {
  const state = get(eqStateAtom);
  const edit = get(bandEditAtom);
  if (!state || !edit) return state;
  const { preset, bands, quieterDb } = edit;
  return {
    ...state,
    quieterDb: quieterDb ?? state.quieterDb,
    presets: state.presets.map((p) => (p.id === preset ? { ...p, bands } : p)),
  };
});

const withPendingAtom = atom((get) => {
  const state = get(withBandsAtom);
  const pending = get(pendingTasteAtom);
  if (!state) return null;
  const show = (o: OutputView) =>
    o.key in pending ? { ...o, taste: pending[o.key] } : o;
  const current = show(state.current);
  const next = state.next && show(state.next);
  return current === state.current && next === state.next
    ? state
    : { ...state, current, next };
});

/** What follows the pointer stays as it was, as the curve draws it itself. */
const duringDragAtom = atom((get) => {
  const state = get(withPendingAtom);
  const drag = get(dragAtom);
  if (!state || state.current.key !== drag?.key) return state;
  const { taste, quieterDb } = drag;
  const current = { ...state.current, taste, tasteMoved: true };
  return { ...state, current, quieterDb };
});

const content = (state: EqState | null) =>
  JSON.stringify({ ...state, rev: undefined, undo: undefined });

/** The state with those dots and adjustments in it. The same object while only `rev` or `undo` changes. */
export const shownEqStateAtom = selectAtom(
  duringDragAtom,
  (state) => state,
  (a, b) => content(a) === content(b),
);

export type EqWindow = "closed" | "panel" | "editor";
export const eqWindowAtom = atom<EqWindow>("closed");

/** Version → its headphones, for those looked up since SONE started. Not from an
 *  incomplete list, as the missing part can still arrive. */
export const knownModelsAtom = atom<Partial<Record<string, FoundModel>>>({});
export const rememberModelAtom = atom(null, (_get, set, found: FoundModel) =>
  set(knownModelsAtom, (known) =>
    found.incomplete
      ? known
      : {
          ...known,
          ...Object.fromEntries(found.model.versions.map((v) => [v.id, found])),
        },
  ),
);

/** People copy from a browser, so this outlives the panel. Without a name of
 *  its own the suggested one is shown. */
export const pasteDraftAtom = atom<{ name: string | null; text: string }>({
  name: null,
  text: "",
});
