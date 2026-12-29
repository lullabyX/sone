import { useCallback } from "react";
import { useStore } from "jotai";
import i18n from "../i18n";
import { castTargetAtom } from "../atoms/cast";
import { eqStateAtom } from "../atoms/equalizer";
import { useToast } from "../contexts/ToastContext";
import type { Toggled } from "../api/equalizer";
import { useEqActions } from "./useEqualizer";

/** Says that the equalizer was switched on or off. */
export function useToggledMessage() {
  const { showToast } = useToast();
  return useCallback(
    (result: Toggled | "casting", isLater = false) => {
      showToast(
        i18n.t(
          `player:equalizer.toggled.${isLater && result === "on" ? "onAfterTrack" : result}`,
        ),
        result === "bitPerfect" || result === "casting" ? "error" : "success",
        undefined,
        undefined,
        "equalizer",
      );
    },
    [showToast],
  );
}

/** Switches the equalizer on or off, and says so. Casting, it only says that
 *  the equalizer is not used. A failure is only shown if it
 *  `isWanted` by then. */
export function useEqShortcut() {
  const store = useStore();
  const { toggle } = useEqActions();
  const say = useToggledMessage();
  return useCallback(
    async (isWanted?: () => boolean) => {
      if (store.get(castTargetAtom)) return say("casting");
      const result = await toggle(isWanted);
      if (result) say(result, store.get(eqStateAtom)?.status === "afterTrack");
    },
    [store, toggle, say],
  );
}
