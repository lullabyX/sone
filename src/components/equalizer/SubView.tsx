import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { ChevronLeft } from "lucide-react";
import type { OutputView } from "../../api/equalizer";
import CastingNote from "./CastingNote";
import { outputName } from "./eqText";
import { Heading } from "./MainView";

interface SubViewProps {
  title: string;
  output: OutputView;
  /** Where SONE plays by now, if that is another output. */
  movedTo: OutputView | null;
  onBack: () => void;
  children: ReactNode;
}

/** A view that was opened from another one, for one output. */
export default function SubView({
  title,
  output,
  movedTo,
  onBack,
  children,
}: SubViewProps) {
  const { t } = useTranslation(["player", "common"]);
  return (
    <>
      <div className="shrink-0 flex items-center gap-1">
        <button
          type="button"
          aria-label={t("common:back")}
          onClick={onBack}
          className="shrink-0 -ml-2 w-8 h-8 grid place-items-center rounded-lg text-th-text-secondary hover:text-th-text-primary hover:bg-th-hl-faint transition-colors duration-150"
        >
          <ChevronLeft size={20} />
        </button>
        <Heading title={title} output={output} />
      </div>
      <CastingNote />
      {movedTo && (
        <p className="shrink-0 -mt-1 text-[12px] leading-4 text-th-text-primary break-words">
          {t("equalizer.movedAway", { output: outputName(movedTo) })}
        </p>
      )}
      {children}
    </>
  );
}
