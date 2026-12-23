import { atom } from "jotai";
import type { EqState, OutputView, Taste } from "../api/equalizer";

/** What the backend said last. Null until it has. */
export const eqStateAtom = atom<EqState | null>(null);

/** Takes a state from an event or an answer. They can come in any order. */
export const receiveEqStateAtom = atom(null, (get, set, state: EqState) => {
  const known = get(eqStateAtom);
  if (!known || state.rev > known.rev) set(eqStateAtom, state);
});

/** Output → dots the backend hasn't confirmed yet. */
export const pendingTasteAtom = atom<Record<string, Taste>>({});

/** The state with those dots in it. */
export const shownEqStateAtom = atom((get) => {
  const state = get(eqStateAtom);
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

export type EqWindow = "closed" | "panel" | "editor";
export const eqWindowAtom = atom<EqWindow>("closed");
