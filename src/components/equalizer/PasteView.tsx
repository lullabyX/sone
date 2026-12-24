import { useId, useState, type FormEvent } from "react";
import { useTranslation } from "react-i18next";
import { useAtom } from "jotai";
import { AlertCircle } from "lucide-react";
import { pasteDraftAtom } from "../../atoms/equalizer";
import { useEqActions } from "../../hooks/useEqualizer";
import { MAX_NAME } from "./NameForm";

const SAMPLE = `Filter 1: ON PK Fc 200 Hz Gain -3.0 dB Q 1.41
Filter 2: ON LSC Fc 105 Hz Gain 6.0 dB Q 0.70`;

/** In a short window the panel scrolls. */
const showWhole = (el: HTMLElement | null) =>
  el?.scrollIntoView?.({ block: "nearest" });

const fieldClass =
  "w-full px-3 rounded-lg bg-th-inset border border-th-border-subtle text-th-text-primary placeholder:text-th-text-muted outline-none focus:border-th-accent";

interface PasteViewProps {
  output: string;
  /** A download may still be on its way. */
  onUse: () => void;
  onDone: () => void;
}

/** Makes a preset of your own from text. */
export default function PasteView({ output, onUse, onDone }: PasteViewProps) {
  const { t } = useTranslation("player");
  const { paste } = useEqActions();
  const id = useId();
  const [draft, setDraft] = useAtom(pasteDraftAtom);
  const [error, setError] = useState<string | null>(null);
  const [isSending, setIsSending] = useState(false);
  const suggested = t("equalizer.unnamed.customCorrection");
  const name = draft.name ?? suggested;
  const isEmpty = draft.text.trim() === "";

  const change = (part: Partial<typeof draft>) => {
    setDraft({ ...draft, ...part });
    setError(null);
  };
  const use = async (e: FormEvent) => {
    e.preventDefault();
    if (isEmpty || isSending) return;
    setIsSending(true);
    onUse();
    const typed = name.trim();
    // Without a name it is called the same, but in any language.
    const problem = await paste(
      output,
      typed === suggested ? "" : typed,
      draft.text,
    );
    setIsSending(false);
    setError(problem);
    if (problem !== null) return;
    setDraft({ name: null, text: "" });
    onDone();
  };

  return (
    <form onSubmit={use} className="min-h-0 flex flex-col gap-3">
      <label className="shrink-0 flex items-center gap-3 text-[12px] text-th-text-muted">
        <span className="shrink-0">{t("equalizer.presetName")}</span>
        <input
          value={name}
          maxLength={MAX_NAME}
          onChange={(e) => change({ name: e.target.value })}
          className={`min-w-0 h-8 text-[13px] ${fieldClass}`}
        />
      </label>
      <div className="shrink-0 text-[12px] leading-[18px] text-th-text-muted">
        <p>{t("equalizer.paste.hint")}</p>
        <p>{t("equalizer.paste.level")}</p>
      </div>
      <textarea
        autoFocus
        aria-label={t("equalizer.paste.text")}
        aria-invalid={error !== null}
        aria-describedby={error === null ? undefined : id}
        value={draft.text}
        placeholder={SAMPLE}
        spellCheck={false}
        onChange={(e) => change({ text: e.target.value })}
        className={`min-h-[84px] py-2 resize-none font-mono text-[11px] leading-4 custom-scrollbar ${fieldClass}`}
        style={{ flex: "0 1 190px" }}
      />
      {error !== null && (
        <p
          id={id}
          ref={showWhole}
          role="alert"
          className="shrink-0 flex gap-2 text-[12px] leading-4 text-th-text-primary"
        >
          <AlertCircle size={16} className="shrink-0 text-th-error" />
          <span className="min-w-0 break-words">{error}</span>
        </p>
      )}
      <button
        type="submit"
        disabled={isEmpty}
        className="shrink-0 h-9 px-4 rounded-lg text-[13px] font-semibold bg-th-accent text-th-on-accent hover:bg-th-accent-hover disabled:bg-th-hl-faint disabled:text-th-text-disabled transition-colors duration-150"
      >
        {t("equalizer.paste.use")}
      </button>
    </form>
  );
}
