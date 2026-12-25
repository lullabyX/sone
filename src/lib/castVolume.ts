import type { createStore } from "jotai";
import { castTargetAtom, castVolumeControlAtom } from "../atoms/cast";

type Store = ReturnType<typeof createStore>;

/** Device volume curves are steep: small steps when the device names none. */
const FALLBACK_STEP = 0.02;

/** The volume key and scroll step while casting; null on this computer. */
export function castVolumeStep(store: Store): number | null {
  if (!store.get(castTargetAtom)) return null;
  return store.get(castVolumeControlAtom).step ?? FALLBACK_STEP;
}

export function stepCastLevel(level: number, by: number): number {
  return Math.min(1, Math.max(0, Math.round((level + by) * 1000) / 1000));
}
