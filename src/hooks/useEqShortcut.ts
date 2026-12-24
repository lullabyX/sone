import { useCallback } from "react";
import { useStore } from "jotai";
import i18n from "../i18n";
import { eqStateAtom } from "../atoms/equalizer";
import { useToast } from "../contexts/ToastContext";
import type { Toggled } from "../api/equalizer";
import { useEqActions } from "./useEqualizer";

/** Says that the equalizer was switched on or off. */
export function useToggledMessage() {
  const { showToast } = useToast();
  return useCallback(
    (result: Toggled, isLater = false) => {
      showToast(
        i18n.t(
          `player:equalizer.toggled.${isLater && result === "on" ? "onAfterTrack" : result}`,
        ),
        result === "bitPerfect" ? "error" : "success",
        undefined,
        undefined,
        "equalizer",
      );
    },
    [showToast],
  );
}

/** Switches the equalizer on or off, and says so. */
export function useEqShortcut() {
  const store = useStore();
  const { toggle } = useEqActions();
  const say = useToggledMessage();
  return useCallback(async () => {
    const result = await toggle();
    if (result) say(result, store.get(eqStateAtom)?.status === "afterTrack");
  }, [store, toggle, say]);
}
