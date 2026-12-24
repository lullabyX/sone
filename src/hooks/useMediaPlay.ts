import { useCallback, useRef } from "react";
import { useStore } from "jotai";
import {
  contextSourceAtom,
  playbackSourceAtom,
  queueEpochAtom,
} from "../atoms/playback";
import { usePlaybackActions } from "./usePlaybackActions";
import {
  claimPlayRequest,
  isLatestPlayRequest,
  usePlaySource,
} from "./usePlaySource";
import { useToast } from "../contexts/ToastContext";
import i18n from "../i18n";
import { playableFromMedia } from "../lib/trackSources";
import type { MediaItemType, Track } from "../types";

const PLAY_REENTRY_GUARD_MS = 250;

export function useMediaPlay() {
  const { playSingle } = usePlaybackActions();
  const playSource = usePlaySource();
  const { showToast } = useToast();
  const store = useStore();
  const lastInvokeRef = useRef(0);

  return useCallback(
    async (item: MediaItemType) => {
      // Skip duplicate fetches on rapid double-clicks of a card.
      const now = Date.now();
      if (now - lastInvokeRef.current < PLAY_REENTRY_GUARD_MS) {
        return false;
      }
      lastInvokeRef.current = now;
      // Video plays through the queue dispatch as a single-item video so
      // currentTrackAtom is set consistently with the audio path.
      if (item.type === "video") {
        const r = await playSingle({
          id: item.id,
          title: item.title,
          itemType: "video",
          imageId: item.imageId,
          duration: item.duration,
          explicit: item.explicit,
          artist: item.artist ? { id: 0, name: item.artist } : undefined,
        } as Track);
        return r.ok || r.reason !== "filtered";
      }
      const request = claimPlayRequest();
      const epoch = store.get(queueEpochAtom);
      const source = store.get(playbackSourceAtom);
      const context = store.get(contextSourceAtom) ?? source;
      // Autoplay also moves the epoch, but keeps the source or returns to the
      // one a queued song had interrupted.
      const replaced = () => {
        if (!isLatestPlayRequest(request)) return true;
        if (store.get(queueEpochAtom) === epoch) return false;
        const now = store.get(playbackSourceAtom);
        return now !== source && now !== context;
      };
      try {
        const playable = await playableFromMedia(item);
        if (replaced()) return false;
        return playable ? await playSource(playable) : false;
      } catch (err) {
        if (replaced()) return false;
        console.error("Failed to play media:", err);
        showToast(i18n.t("menus:playback.playFailed"), "error");
        return false;
      }
    },
    [store, playSingle, playSource, showToast],
  );
}
