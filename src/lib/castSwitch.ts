import type { createStore } from "jotai";
import { invoke } from "@tauri-apps/api/core";
import {
  castReceiverAtom,
  castTargetAtom,
  castVolumeControlAtom,
  localVolumeBeforeCastAtom,
  NO_CAST_VOLUME_CONTROL,
} from "../atoms/cast";
import { bitPerfectAtom, volumeAtom } from "../atoms/playback";

type Store = ReturnType<typeof createStore>;

// Switches run one at a time, in order, whoever asked.
let chain: Promise<void> = Promise.resolve();

export function enqueueCastSwitch(run: () => Promise<void>): Promise<void> {
  const next = chain.then(run);
  chain = next.catch(() => {});
  return next;
}

export async function restoreLocalVolume(store: Store): Promise<void> {
  const saved = store.get(localVolumeBeforeCastAtom);
  store.set(localVolumeBeforeCastAtom, null);
  if (saved === null) return;
  store.set(volumeAtom, saved);
  // A level sent while the device was being stopped reaches this player, and
  // bit-perfect plays at full level only.
  const level = store.get(bitPerfectAtom) ? 1 : saved;
  await invoke("set_volume", { level }).catch((e) =>
    console.error("Failed to restore the volume:", e),
  );
}

/** Ends the session and puts the local volume back; playback is left stopped. */
export async function disconnectCast(store: Store): Promise<void> {
  await invoke("cast_disconnect").catch((e) =>
    console.error("Failed to disconnect the cast device:", e),
  );
  store.set(castTargetAtom, null);
  store.set(castReceiverAtom, null);
  store.set(castVolumeControlAtom, NO_CAST_VOLUME_CONTROL);
  await restoreLocalVolume(store);
}

/** Moves output back to this computer without replaying anything. */
export function returnToThisComputer(store: Store): Promise<void> {
  return enqueueCastSwitch(async () => {
    if (store.get(castTargetAtom)) await disconnectCast(store);
  });
}
