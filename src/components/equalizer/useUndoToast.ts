import { useCallback } from "react";
import { useTranslation } from "react-i18next";
import type { UndoToken } from "../../api/equalizer";
import { useToast } from "../../contexts/ToastContext";
import { useEqActions } from "../../hooks/useEqualizer";

const UNDO_MS = 8000;

/** Says what was done and offers to undo it. The backend can only undo the
 *  newest step, whatever it was about, so a message replaces the one before. */
export function useUndoToast() {
  const { t } = useTranslation(["player", "menus"]);
  const { showToast } = useToast();
  const { undo } = useEqActions();
  return useCallback(
    (message: string, token: UndoToken) =>
      showToast(
        message,
        "success",
        UNDO_MS,
        {
          label: t("menus:selection.undo"),
          onClick: () =>
            void undo(token).then((isUndone) => {
              if (!isUndone) showToast(t("equalizer.undoGone"), "error");
            }),
        },
        "equalizer-undo",
      ),
    [t, showToast, undo],
  );
}
