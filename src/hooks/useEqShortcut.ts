import { useCallback } from "react";
import { useStore } from "jotai";
import i18n from "../i18n";
import { eqStateAtom } from "../atoms/equalizer";
import { useToast } from "../contexts/ToastContext";
import { useEqActions } from "./useEqualizer";

/** Switches the equalizer on or off, and says so. */
export function useEqShortcut() {
  const store = useStore();
  const { toggle } = useEqActions();
  const { showToast } = useToast();
  return useCallback(async () => {
    const result = await toggle();
    if (!result) return;
    const startsLater =
      result === "on" && store.get(eqStateAtom)?.status === "afterTrack";
    showToast(
      i18n.t(
        `player:equalizer.toggled.${startsLater ? "onAfterTrack" : result}`,
      ),
      result === "bitPerfect" ? "error" : "success",
      undefined,
      undefined,
      "equalizer",
    );
  }, [store, toggle, showToast]);
}
