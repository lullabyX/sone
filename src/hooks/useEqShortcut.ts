import { useCallback } from "react";
import { useStore } from "jotai";
import i18n from "../i18n";
import { eqStateAtom } from "../atoms/equalizer";
import { currentVideoAtom } from "../atoms/video";
import { useToast } from "../contexts/ToastContext";
import type { Toggled } from "../api/equalizer";
import { useEqActions } from "./useEqualizer";

/** Says that the equalizer was switched on or off. */
export function useToggledMessage() {
  const store = useStore();
  const { showToast } = useToast();
  return useCallback(
    (result: Toggled, isLater = false) => {
      // A video covers the panel, which says it otherwise.
      const hasVideo = store.get(currentVideoAtom) !== null;
      showToast(
        i18n.t(
          result === "bitPerfect"
            ? "player:equalizer.toggled.bitPerfect"
            : hasVideo
              ? `player:equalizer.toggled.${result}Video`
              : `player:equalizer.toggled.${isLater && result === "on" ? "onAfterTrack" : result}`,
        ),
        result === "bitPerfect" ? "error" : "success",
        undefined,
        undefined,
        "equalizer",
      );
    },
    [store, showToast],
  );
}

/** Switches the equalizer on or off, and says so. A failure is only shown if it
 *  `isWanted` by then. */
export function useEqShortcut() {
  const store = useStore();
  const { toggle } = useEqActions();
  const say = useToggledMessage();
  return useCallback(
    async (isWanted?: () => boolean) => {
      const result = await toggle(isWanted);
      if (result) say(result, store.get(eqStateAtom)?.status === "afterTrack");
    },
    [store, toggle, say],
  );
}
