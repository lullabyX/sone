import type { RefObject } from "react";
import { useTranslation } from "react-i18next";
import type { Preset } from "../../api/equalizer";
import { useEqActions } from "../../hooks/useEqualizer";
import { canUndoEdits } from "./eqText";
import { useFocusBack } from "./focus";
import NameForm from "./NameForm";
import type { useBandEdits } from "./useBandEdits";
import { useUndoToast } from "./useUndoToast";

const buttonClass =
  "shrink-0 h-8 px-2.5 rounded-lg text-[13px] font-medium transition-colors duration-150";
const buttonLook = (disabled: boolean) =>
  disabled
    ? "bg-th-hl-faint text-th-text-disabled cursor-default"
    : "bg-th-button text-th-text-primary hover:bg-th-button-hover";

interface EditorActionsProps {
  preset: Preset | null;
  isOff: boolean;
  /** No more adjustments fit. */
  isFull: boolean;
  /** A name is asked for, in place of the buttons. */
  isNaming: boolean;
  addRef: RefObject<HTMLButtonElement | null>;
  edits: ReturnType<typeof useBandEdits>;
  onAdd: () => void;
  onNaming: (isNaming: boolean) => void;
}

/** The buttons below the table. */
export default function EditorActions({
  preset,
  isOff,
  isFull,
  isNaming,
  addRef,
  edits,
  onAdd,
  onNaming,
}: EditorActionsProps) {
  const { t } = useTranslation("player");
  const { undoEdits } = useEqActions();
  const offerUndo = useUndoToast();
  const saveRef = useFocusBack(isNaming);
  const suggested = t("equalizer.unnamed.myPreset");

  const undoAll = async () => {
    if (isOff || !preset) return;
    await edits.finish();
    const token = await undoEdits(preset.id);
    if (token !== null) offerUndo(t("equalizer.editor.undone"), token);
  };

  return (
    <div className="shrink-0 flex h-8 items-center gap-2">
      {isNaming ? (
        <NameForm
          suggested={suggested}
          // Without a name it is called the same, but in any language.
          onSave={(name) => edits.saveAs(name === suggested ? "" : name)}
          onClose={() => onNaming(false)}
        />
      ) : (
        <>
          <button
            ref={addRef}
            type="button"
            aria-disabled={isOff || isFull}
            onClick={onAdd}
            className={`${buttonClass} ${buttonLook(isOff || isFull)}`}
          >
            {t("equalizer.editor.add")}
          </button>
          {preset && canUndoEdits(preset) && (
            <button
              type="button"
              aria-disabled={isOff}
              onClick={() => void undoAll()}
              className={`${buttonClass} ${buttonLook(isOff)}`}
            >
              {t("equalizer.editor.undoAll")}
            </button>
          )}
          {preset && (
            <button
              ref={saveRef}
              type="button"
              aria-disabled={isOff}
              onClick={() => !isOff && onNaming(true)}
              className={`ml-auto ${buttonClass} ${buttonLook(isOff)}`}
            >
              {t("equalizer.saveNew")}
            </button>
          )}
        </>
      )}
    </div>
  );
}
