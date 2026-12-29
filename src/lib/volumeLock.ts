import type { createStore } from "jotai";
import { castTargetAtom } from "../atoms/cast";
import { volumeLockedAtom } from "../atoms/playback";
import i18n from "../i18n";

type Store = ReturnType<typeof createStore>;

/** The cast device whose volume is fixed; null: bit-perfect output. */
export interface VolumeLock {
  device: string | null;
}

/** What keeps the volume from being changed, or null when it can be. */
export function volumeLock(store: Store): VolumeLock | null {
  if (!store.get(volumeLockedAtom)) return null;
  return { device: store.get(castTargetAtom)?.name ?? null };
}

/** That in words, in this window's language. */
export function volumeLockReason({ device }: VolumeLock): string {
  return device === null
    ? i18n.t("player:volume.disabledBitPerfect")
    : i18n.t("player:volume.deviceFixed", { device });
}
