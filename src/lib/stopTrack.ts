import { invoke } from "@tauri-apps/api/core";

let stops = 0;

/** Counts stops, to tell that a song waiting to be tried again is no longer wanted. */
export const stopCount = (): number => stops;

export async function stopTrack(): Promise<void> {
  stops++;
  await invoke("stop_track").catch(() => {});
}
