import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Pencil, Trash2 } from "lucide-react";
import type { Preset } from "../../api/equalizer";
import { useEqActions } from "../../hooks/useEqualizer";
import { isEdited, presetName, versionDetail } from "./eqText";
import { useFocusBack } from "./focus";
import NameForm from "./NameForm";
import PickRow from "./PickRow";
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
  const detail = kind === "own" ? null : versionDetail(version, credit);
  return (
    <>
      {isEdited(preset) && `${t("equalizer.credit.edited")} · `}
      {detail && `${detail} · `}
      {credit && (
        <CreditLine
          credit={credit}
          basedOn={kind === "own" ? basedOn : null}
          isPlain
        />
      )}
    </>
  );
}

const iconClass =
  "p-1.5 rounded-md text-th-text-muted hover:text-th-text-primary hover:bg-th-hl-med opacity-0 group-hover:opacity-100 group-focus-within:opacity-100 focus-visible:opacity-100";

interface PresetRowProps {
  preset: Preset;
  isInUse: boolean;
  option: { id: string; isActive: boolean };
  onPick: () => void;
}

/** One of your presets, which can be renamed and removed. */
export default function PresetRow({ preset, ...row }: PresetRowProps) {
  const { t } = useTranslation("player");
  const { rename, remove } = useEqActions();
  const offerUndo = useUndoToast();
  const [isNaming, setIsNaming] = useState(false);
  const renameRef = useFocusBack(isNaming);
  const { id, kind } = preset;
  const name = presetName(preset);

  if (isNaming)
    return (
      <div className="flex items-center min-h-10 px-2.5 py-1.5">
        <NameForm
          suggested={name}
          onSave={async (typed) => typed === name || rename(id, typed)}
          onClose={() => setIsNaming(false)}
        />
      </div>
    );

  const drop = async () => {
    const token = await remove(id);
    if (token !== null)
      offerUndo(t("equalizer.choose.removed", { name }), token);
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
          onClick={() => setIsNaming(true)}
          className={iconClass}
        >
          <Pencil size={14} />
        </button>
      )}
      <button
        type="button"
        title={removeText}
        aria-label={removeText}
        onClick={() => void drop()}
        className={iconClass}
      >
        <Trash2 size={14} />
      </button>
    </PickRow>
  );
}
