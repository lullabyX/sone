import { useState } from "react";
import { Trans, useTranslation } from "react-i18next";
import type { OutputView, Preset } from "../../api/equalizer";
import { useEqActions } from "../../hooks/useEqualizer";
import { presetName } from "./eqText";
import { useFocusBack } from "./focus";
import NameForm from "./NameForm";
import { useUndoToast } from "./useUndoToast";

const mainClass = "text-[12px] font-semibold text-th-accent hover:underline";
const quietClass =
  "shrink-0 text-[12px] font-medium text-th-text-muted hover:text-th-text-primary transition-colors duration-150";

interface TasteActionsProps {
  output: OutputView;
  preset: Preset | null;
}

/** What can be done with moved dots. */
export default function TasteActions({ output, preset }: TasteActionsProps) {
  const { t } = useTranslation("player");
  const { saveOwn, updateOwn, resetTaste } = useEqActions();
  const offerUndo = useUndoToast();
  const [isNaming, setIsNaming] = useState(false);
  /** The preset shown when the name was asked for. */
  const [copied, setCopied] = useState(output.preset);
  const saveRef = useFocusBack(isNaming);
  const suggested = t("equalizer.unnamed.myPreset");

  if (isNaming)
    return (
      <NameForm
        suggested={suggested}
        // Without a name it is called the same, but in any language.
        onSave={async (name) => {
          const given = name === suggested ? "" : name;
          return (await saveOwn(output.key, copied, given)) !== null;
        }}
        onClose={() => setIsNaming(false)}
      />
    );

  const isOwn = preset?.kind === "own";
  const reset = async () => {
    const token = await resetTaste(output.key);
    if (token !== null) offerUndo(t("equalizer.resetDone"), token);
  };

  return (
    <div className="flex w-full items-center justify-between gap-2">
      <div className="flex min-w-0 items-center gap-2.5">
        {isOwn && (
          <button
            type="button"
            title={presetName(preset)}
            onClick={() => void updateOwn(output.key)}
            className={`flex min-w-0 whitespace-pre ${mainClass}`}
          >
            <Trans
              t={t}
              i18nKey="equalizer.update"
              values={{ name: presetName(preset) }}
              components={{ name: <span className="min-w-0 truncate" /> }}
            />
          </button>
        )}
        <button
          ref={saveRef}
          type="button"
          onClick={() => {
            setCopied(output.preset);
            setIsNaming(true);
          }}
          className={isOwn ? quietClass : `shrink-0 ${mainClass}`}
        >
          {isOwn ? t("equalizer.saveNew") : t("equalizer.save")}
        </button>
      </div>
      <button type="button" onClick={() => void reset()} className={quietClass}>
        {t("equalizer.reset")}
      </button>
    </div>
  );
}
