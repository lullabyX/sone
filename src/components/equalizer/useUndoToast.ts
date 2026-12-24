import { useCallback } from "react";
import { useTranslation } from "react-i18next";
import type { UndoToken } from "../../api/equalizer";
import { isUndoOverAtom } from "../../atoms/equalizer";
import { useToast } from "../../contexts/ToastContext";
import { useEqActions } from "../../hooks/useEqualizer";

const UNDO_MS = 8000;

/** Says what was done and offers to undo it, for as long as that works. The
 *  backend keeps the newest removal and the newest other step, so there is one
 *  message for each. */
export function useUndoToast() {
  const { t } = useTranslation(["player", "menus"]);
  const { showToast } = useToast();
  const { undo } = useEqActions();
  return useCallback(
    (message: string, token: UndoToken, step: "removal" | "other" = "other") =>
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
          isOver: isUndoOverAtom(token),
        },
        `equalizer-undo-${step}`,
      ),
    [t, showToast, undo],
  );
}
