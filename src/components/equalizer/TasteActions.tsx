import { useEffect, useRef, useState, type FormEvent } from "react";
import { Trans, useTranslation } from "react-i18next";
import type { OutputView, Preset } from "../../api/equalizer";
import { useEqualizer } from "../../hooks/useEqualizer";
import { useEscapeDismiss } from "../../hooks/useEscapeDismiss";
import { DISMISS_PRIORITY } from "../../lib/dismissStack";
import { presetName } from "./eqText";
import { useUndoToast } from "./useUndoToast";

const MAX_NAME = 100;
const mainClass = "text-[12px] font-semibold text-th-accent hover:underline";
const quietClass =
  "shrink-0 text-[12px] font-medium text-th-text-muted hover:text-th-text-primary transition-colors duration-150";

interface NameFormProps {
  onSave: (name: string) => Promise<boolean>;
  onClose: () => void;
}

function NameForm({ onSave, onClose }: NameFormProps) {
  const { t } = useTranslation(["player", "common"]);
  const [suggested] = useState(() => t("equalizer.unnamed.myPreset"));
  const [name, setName] = useState(suggested);
  const [isSaving, setIsSaving] = useState(false);
  const fieldRef = useRef<HTMLInputElement>(null);
  useEffect(() => fieldRef.current?.select(), []);
  useEscapeDismiss(true, onClose, DISMISS_PRIORITY.equalizer);

  const save = async (e: FormEvent) => {
    e.preventDefault();
    if (isSaving) return;
    setIsSaving(true);
    const typed = name.trim();
    // Without a name it is called the same, but in any language.
    if (await onSave(typed === suggested ? "" : typed)) onClose();
    else setIsSaving(false);
  };

  return (
    <form onSubmit={save} className="flex w-full items-center gap-3">
      <input
        ref={fieldRef}
        autoFocus
        value={name}
        maxLength={MAX_NAME}
        onChange={(e) => setName(e.target.value)}
        aria-label={t("equalizer.presetName")}
        className="min-w-0 flex-1 h-6 px-2 rounded-md bg-th-inset border border-th-border-subtle text-[12px] text-th-text-primary outline-none focus:border-th-accent"
      />
      <button type="submit" className={`shrink-0 ${mainClass}`}>
        {t("common:save")}
      </button>
      <button type="button" onClick={onClose} className={quietClass}>
        {t("common:cancel")}
      </button>
    </form>
  );
}

interface TasteActionsProps {
  output: OutputView;
  preset: Preset | null;
}

/** What can be done with moved dots. */
export default function TasteActions({ output, preset }: TasteActionsProps) {
  const { t } = useTranslation("player");
  const { saveOwn, updateOwn, resetTaste } = useEqualizer();
  const offerUndo = useUndoToast();
  const [isNaming, setIsNaming] = useState(false);
  const saveRef = useRef<HTMLButtonElement>(null);
  const isBackRef = useRef(false);

  // The field had the focus, so it goes back to where it came from.
  useEffect(() => {
    if (!isNaming && isBackRef.current) saveRef.current?.focus();
    isBackRef.current = false;
  }, [isNaming]);

  if (isNaming)
    return (
      <NameForm
        onSave={(name) => saveOwn(output.key, name)}
        onClose={() => {
          isBackRef.current =
            document.activeElement instanceof HTMLInputElement;
          setIsNaming(false);
        }}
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
          onClick={() => setIsNaming(true)}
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
