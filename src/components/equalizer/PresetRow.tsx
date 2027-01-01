import { useTranslation } from "react-i18next";
import { Pencil, Trash2 } from "lucide-react";
import type { Preset } from "../../api/equalizer";
import { useEqActions } from "../../hooks/useEqualizer";
import { isEdited, presetDetail, presetName, versionDetail } from "./eqText";
import { useFocusBack } from "./focus";
import NameForm from "./NameForm";
import PickRow, { rowButtonClass } from "./PickRow";
import { CreditLine } from "./PresetCredit";
import { useUndoToast } from "./useUndoToast";

/** What tells it apart from another one with the same name. */
function Detail({ preset }: { preset: Preset }) {
  const { t } = useTranslation("player");
  const { kind, version, credit, basedOn } = preset;
  if (kind === "own" && !credit)
    return basedOn
      ? t("equalizer.credit.basedOn", { name: basedOn })
      : t("equalizer.ownPreset");
  const about = [
    isEdited(preset) && t("equalizer.credit.edited"),
    kind === "headphones" && versionDetail(version, credit),
  ].filter(Boolean);
  // The credit has its own line, or it would break in the middle.
  return (
    <>
      {about.length > 0 && <span className="block">{about.join(" · ")}</span>}
      {credit && (
        <span className="block">
          {/* Read out, and for where only the text counts. */}
          {about.length > 0 && <span className="sr-only"> · </span>}
          <CreditLine
            credit={credit}
            basedOn={kind === "own" ? basedOn : null}
            isPlain
          />
        </span>
      )}
    </>
  );
}

interface PresetRowProps {
  preset: Preset;
  /** Another one in the list is called the same. */
  hasNamesake: boolean;
  isInUse: boolean;
  option: { id: string; isActive: boolean };
  onPick: () => void;
  /** Its name is being changed. */
  isNaming: boolean;
  onNaming: (isNaming: boolean) => void;
}

/** One of your presets, which can be renamed and removed. */
export default function PresetRow({
  preset,
  hasNamesake,
  isNaming,
  onNaming,
  ...row
}: PresetRowProps) {
  const { t } = useTranslation("player");
  const { rename, remove } = useEqActions();
  const offerUndo = useUndoToast();
  const renameRef = useFocusBack(isNaming);
  const { id, kind } = preset;
  const name = presetName(preset);

  if (isNaming)
    return (
      <div className="flex items-center min-h-10 px-2.5 py-1.5">
        <NameForm
          suggested={name}
          onSave={async (typed) => typed === name || rename(id, typed)}
          onClose={() => onNaming(false)}
        />
      </div>
    );

  const drop = async () => {
    const token = await remove(id);
    if (token !== null)
      offerUndo(t("equalizer.choose.removed", { name }), token, "removal");
  };
  const removeText = t("equalizer.choose.remove", { name });
  const renameText = t("equalizer.choose.rename", { name });

  return (
    <PickRow {...row} title={name} detail={<Detail preset={preset} />}>
      {kind === "own" && (
        <button
          ref={renameRef}
          type="button"
          title={renameText}
          aria-label={renameText}
          onClick={() => onNaming(true)}
          className={rowButtonClass}
        >
          <Pencil size={14} />
        </button>
      )}
      <button
        type="button"
        title={removeText}
        aria-label={
          hasNamesake ? `${removeText}, ${presetDetail(preset)}` : removeText
        }
        // The next row moves up under further clicks, and only one removal can be undone.
        onClick={(e) => e.detail < 2 && void drop()}
        className={rowButtonClass}
      >
        <Trash2 size={14} />
      </button>
    </PickRow>
  );
}
