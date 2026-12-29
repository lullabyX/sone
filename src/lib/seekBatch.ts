import type { createStore } from "jotai";
import { currentTrackAtom } from "../atoms/playback";
import { notifySeek } from "./playbackPosition";

type Store = ReturnType<typeof createStore>;

/** Holds seeks for `delayMs` so a burst runs once, at the last position. */
export function createSeekBatch(
  delayMs: number,
  run: (positionSecs: number) => void,
) {
  let target: number | null = null;
  let timer: ReturnType<typeof setTimeout> | null = null;
  const cancel = () => {
    if (timer) clearTimeout(timer);
    timer = null;
    target = null;
  };
  return {
    /** Where the seek waiting to run goes. */
    pending: (): number | null => target,
    seek(positionSecs: number) {
      if (timer) clearTimeout(timer);
      target = positionSecs;
      timer = setTimeout(() => {
        const at = positionSecs;
        timer = null;
        target = null;
        run(at);
      }, delayMs);
    },
    cancel,
  };
}

const DEVICE_SEEK_BATCH_MS = 300;

let queued: { trackId: number; seekTo: (at: number) => unknown } | null = null;
const deviceSeeks = createSeekBatch(DEVICE_SEEK_BATCH_MS, (at) => {
  const seek = queued;
  queued = null;
  seek?.seekTo(at);
});

const currentTrackId = (store: Store) => store.get(currentTrackAtom)?.id;

/** Casting, each seek restarts the stream: a burst of media keys or remote
 *  presses runs once, at the last position, and only for the same track. */
export function seekOnDevice(
  store: Store,
  positionSecs: number,
  seekTo: (positionSecs: number) => unknown,
) {
  const trackId = currentTrackId(store);
  if (trackId === undefined) return;
  queued = {
    trackId,
    seekTo: (at) => {
      if (currentTrackId(store) === trackId) seekTo(at);
    },
  };
  notifySeek(positionSecs);
  deviceSeeks.seek(positionSecs);
}

/** Where a seek still waiting for the current track goes. */
export function pendingDeviceSeek(store: Store): number | null {
  return queued && queued.trackId === currentTrackId(store)
    ? deviceSeeks.pending()
    : null;
}

export function cancelDeviceSeek() {
  queued = null;
  deviceSeeks.cancel();
}
