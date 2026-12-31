import { invoke } from "@tauri-apps/api/core";
import type { createStore } from "jotai";
import { deleteLocalData } from "../api/local";
import { savePlaybackQueue } from "../api/tidal";
import { localDeletionAtom } from "../atoms/local";
import {
  currentTrackAtom,
  isPlayingAtom,
  manualQueueAtom,
  queueAtom,
} from "../atoms/playback";
import {
  buildPlaybackSnapshot,
  hasLocalInPlayback,
  PLAYBACK_STATE_KEY,
  removeLocalFromPlayback,
} from "./localPlayback";
import { playbackSnapshot } from "./mcpSnapshot";
import {
  getInterpolatedPosition,
  isPlaybackLoading,
  waitWhile,
} from "./playbackPosition";

type Store = ReturnType<typeof createStore>;

/** A busy audio device is retried for 5 seconds. */
const MAX_WAIT_MS = 6000;

async function savePlayback(store: Store): Promise<void> {
  const snapshot = buildPlaybackSnapshot(store);
  try {
    localStorage.setItem(PLAYBACK_STATE_KEY, snapshot);
  } catch (err) {
    console.error("Failed to persist playback state:", err);
  }
  await savePlaybackQueue(snapshot).catch((err) =>
    console.error("Failed to save playback queue to backend:", err),
  );
}

async function forgetInPlayback(store: Store): Promise<void> {
  await removeLocalFromPlayback(store);
  await savePlayback(store);
  await invoke(
    "mcp_publish_state",
    playbackSnapshot(
      store.get(currentTrackAtom),
      store.get(isPlayingAtom),
      Math.round(getInterpolatedPosition()),
      [...store.get(manualQueueAtom), ...store.get(queueAtom)],
    ),
  ).catch((err) => console.warn("mcp_publish_state failed:", err));
}

/** False when something could not be deleted. */
export async function deleteLocalMusic(store: Store): Promise<boolean> {
  store.set(localDeletionAtom, "running");
  let succeeded = false;
  try {
    // A play still starting would put its song, or the history, back.
    await waitWhile(isPlaybackLoading, MAX_WAIT_MS);
    await forgetInPlayback(store);

    const deleted = await deleteLocalData().then(
      () => true,
      (err) => {
        console.error("Failed to delete the local music data:", err);
        return false;
      },
    );

    await waitWhile(isPlaybackLoading, MAX_WAIT_MS);
    if (hasLocalInPlayback(store)) await forgetInPlayback(store);
    succeeded = deleted;
  } catch (err) {
    console.error("Failed to delete the local music data:", err);
  } finally {
    store.set(localDeletionAtom, succeeded ? null : "failed");
  }
  return succeeded;
}
