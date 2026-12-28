import { useRef } from "react";
import { useTranslation } from "react-i18next";

const TAGS = ["{track}", "{artist}", "{album}"] as const;

/** A text with track tags, and buttons that insert them at the caret. */
export default function TrackTextField({
  id,
  label,
  value,
  placeholder,
  onChange,
}: {
  id: string;
  label: string;
  value: string;
  placeholder: string;
  onChange: (text: string) => void;
}) {
  const { t } = useTranslation("settings");
  const inputRef = useRef<HTMLInputElement>(null);

  const insertTag = (tag: string) => {
    const el = inputRef.current;
    const s = el?.selectionStart ?? value.length;
    onChange(value.slice(0, s) + tag + value.slice(s));
    requestAnimationFrame(() => {
      if (!el) return;
      const caret = s + tag.length;
      el.focus();
      el.setSelectionRange(caret, caret);
    });
  };

  return (
    <>
      <label htmlFor={id} className="block text-[11px] text-th-text-muted">
        {label}
      </label>
      <input
        id={id}
        ref={inputRef}
        type="text"
        value={value}
        onChange={(e) => onChange(e.target.value)}
        placeholder={placeholder}
        className="w-full px-2.5 py-1.5 rounded-md bg-th-inset border border-th-border-subtle text-[12px] text-th-text-primary placeholder:text-th-text-disabled focus:border-th-accent/50 focus:outline-none"
      />

      <div className="flex flex-wrap items-center gap-[7px] pt-1.5">
        <span className="text-[11px] text-th-text-muted">
          {t("discord.tags")}
        </span>
        {TAGS.map((tag) => (
          <button
            key={tag}
            type="button"
            onClick={() => insertTag(tag)}
            className="font-mono text-[11px] font-semibold text-th-accent rounded-[7px] px-2 py-[3px] border border-th-accent/30 bg-th-accent/10 hover:bg-th-accent/20 active:scale-[0.94] transition-[background,transform]"
          >
            {tag}
          </button>
        ))}
      </div>
    </>
  );
}
