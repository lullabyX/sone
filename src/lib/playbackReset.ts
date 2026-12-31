import { clearResumePoint } from "./playbackPosition";
import { stopTrack } from "./stopTrack";
import type { createStore } from "jotai";
import {
  contextSourceAtom,
  currentTrackAtom,
  historyAtom,
  isPlayingAtom,
  manualQueueAtom,
  originalQueueAtom,
  playbackSourceAtom,
  queueAtom,
  queueEpochAtom,
} from "../atoms/playback";

type Store = ReturnType<typeof createStore>;

export function resetPlaybackForContentChange(store: Store): void {
  void stopTrack();
  clearResumePoint();
  store.set(currentTrackAtom, null);
  store.set(isPlayingAtom, false);
  store.set(queueAtom, []);
  store.set(manualQueueAtom, []);
  store.set(originalQueueAtom, null);
  store.set(historyAtom, []);
  store.set(playbackSourceAtom, null);
  store.set(contextSourceAtom, null);
  store.set(queueEpochAtom, store.get(queueEpochAtom) + 1);
}
