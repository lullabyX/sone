import { useCallback } from "react";
import { useTranslation } from "react-i18next";
import type { UndoToken } from "../../api/equalizer";
import { useToast } from "../../contexts/ToastContext";
import { useEqualizer } from "../../hooks/useEqualizer";

const UNDO_MS = 8000;

/** Says what was done and offers to undo it. */
export function useUndoToast() {
  const { t } = useTranslation(["player", "menus"]);
  const { showToast } = useToast();
  const { undo } = useEqualizer();
  return useCallback(
    (message: string, token: UndoToken) =>
      showToast(message, "success", UNDO_MS, {
        label: t("menus:selection.undo"),
        onClick: () =>
          void undo(token).then((isUndone) => {
            if (!isUndone) showToast(t("equalizer.undoGone"), "error");
          }),
      }),
    [t, showToast, undo],
  );
}
