import { useEffect, useRef, useState, type FormEvent } from "react";
import { useTranslation } from "react-i18next";
import { useEscapeDismiss } from "../../hooks/useEscapeDismiss";
import { DISMISS_PRIORITY } from "../../lib/dismissStack";
import { useSuggestedName } from "./useSuggestedName";

export const MAX_NAME = 100;

interface NameFormProps {
  /** What the field starts with. */
  suggested: string;
  /** False keeps the field open. */
  onSave: (name: string) => Promise<boolean>;
  onClose: () => void;
}

/** Asks for the name of a preset that is about to be made. */
export function NewNameForm({
  onSave,
  onClose,
}: Omit<NameFormProps, "suggested">) {
  const { suggested, toSend } = useSuggestedName("myPreset");
  return (
    <NameForm
      suggested={suggested}
      onSave={(name) => onSave(toSend(name))}
      onClose={onClose}
    />
  );
}

/** Asks for a preset's name in place. */
export default function NameForm({
  suggested,
  onSave,
  onClose,
}: NameFormProps) {
  const { t } = useTranslation(["player", "common"]);
  const [name, setName] = useState(suggested);
  const [isSaving, setIsSaving] = useState(false);
  const fieldRef = useRef<HTMLInputElement>(null);
  useEffect(() => fieldRef.current?.select(), []);
  useEscapeDismiss(true, onClose, DISMISS_PRIORITY.equalizer);

  const save = async (e: FormEvent) => {
    e.preventDefault();
    if (isSaving) return;
    setIsSaving(true);
    if (await onSave(name.trim())) onClose();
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
      <button
        type="submit"
        className="shrink-0 text-[12px] font-semibold text-th-accent hover:underline"
      >
        {t("common:save")}
      </button>
      <button
        type="button"
        onClick={onClose}
        className="shrink-0 text-[12px] font-medium text-th-text-muted hover:text-th-text-primary transition-colors duration-150"
      >
        {t("common:cancel")}
      </button>
    </form>
  );
}
