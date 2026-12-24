import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { ChevronDown } from "lucide-react";
import { useEscapeDismiss } from "../../hooks/useEscapeDismiss";
import { useLanguagePicker } from "../../hooks/useLanguagePicker";
import { DISMISS_PRIORITY } from "../../lib/dismissStack";
import SettingRow from "./SettingRow";

export default function LanguageSection() {
  const { t } = useTranslation("settings");
  const { options, selected, choose } = useLanguagePicker();
  const [open, setOpen] = useState(false);
  const containerRef = useRef<HTMLDivElement>(null);
  const buttonRef = useRef<HTMLButtonElement>(null);

  // The focused option goes away with the list.
  const close = () => {
    buttonRef.current?.focus();
    setOpen(false);
  };
  useEscapeDismiss(open, close, DISMISS_PRIORITY.contextMenu);

  useEffect(() => {
    if (!open) return;
    const handler = (e: MouseEvent) => {
      if (!containerRef.current?.contains(e.target as Node)) setOpen(false);
    };
    document.addEventListener("mousedown", handler);
    return () => document.removeEventListener("mousedown", handler);
  }, [open]);

  if (options.length === 0) return null;

  return (
    <div className="mb-6">
      <p className="text-[10.5px] font-bold tracking-[1.4px] uppercase text-th-text-faint mb-2.5">
        {t("language.title")}
      </p>
      <div className="rounded-[14px] bg-th-surface border border-th-border-subtle">
        <SettingRow title={t("language.appLanguage")}>
          <div ref={containerRef} className="relative w-[190px] shrink-0">
            <button
              ref={buttonRef}
              aria-expanded={open}
              onClick={() => setOpen(!open)}
              className="w-full flex items-center justify-between gap-2 px-2.5 py-1.5 rounded-md bg-th-inset border border-th-border-subtle text-[12px] text-th-text-secondary hover:border-th-accent/50 transition-colors"
            >
              <span className="truncate">
                {options.find((o) => o.pref === selected)?.name}
              </span>
              <ChevronDown
                size={12}
                className={`shrink-0 transition-transform ${open ? "rotate-180" : ""}`}
              />
            </button>
            {open && (
              <div className="absolute left-0 right-0 mt-1 bg-th-elevated border border-th-border-subtle rounded-md shadow-xl z-10 py-1">
                {options.map(({ pref, name }) => (
                  <button
                    key={pref}
                    onClick={() => {
                      close();
                      void choose(pref);
                    }}
                    className={`w-full text-left px-2.5 py-1.5 text-[12px] transition-colors ${
                      selected === pref
                        ? "text-th-accent bg-th-accent/10"
                        : "text-th-text-secondary hover:bg-th-border-subtle"
                    }`}
                  >
                    {name}
                  </button>
                ))}
              </div>
            )}
          </div>
        </SettingRow>
      </div>
    </div>
  );
}
