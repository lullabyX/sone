import { Trans, useTranslation } from "react-i18next";
import logo from "../../assets/opra-logo.png";
import { AUTOEQ, OPRA, ORATORY } from "./links";
import OutLink from "./OutLink";

interface SearchCreditProps {
  /** False where the list offers it already. */
  hasPaste: boolean;
  onPaste: () => void;
}

/** OPRA asks for its logo, what it is, and a link wherever its data can be
 *  browsed. */
export function OpraCredit() {
  const { t } = useTranslation("player");
  return (
    <div className="flex items-center gap-2.5">
      {/* The logo has one dark colour, so it takes the text's instead. */}
      <span
        role="img"
        aria-label="OPRA"
        className="shrink-0 w-[46px] h-[18px] bg-th-text-secondary"
        style={{ mask: `url("${logo}") center / contain no-repeat` }}
      />
      <p className="text-[11px] leading-[15px]">
        <Trans
          t={t}
          i18nKey="equalizer.choose.opra"
          components={{ more: <OutLink href={OPRA} /> }}
        />
      </p>
    </div>
  );
}

/** Where the presets come from. */
export default function SearchCredit({ hasPaste, onPaste }: SearchCreditProps) {
  const { t } = useTranslation("player");
  return (
    <div className="shrink-0 pt-2.5 border-t border-th-border-subtle text-th-text-muted">
      <div className="flex items-baseline justify-between gap-3 text-[12px] leading-[18px]">
        <p className="min-w-0">
          <Trans
            t={t}
            i18nKey="equalizer.choose.makers"
            components={{
              oratory: <OutLink href={ORATORY} />,
              autoeq: <OutLink href={AUTOEQ} />,
            }}
          />
        </p>
        {/* Hidden it keeps its place, or the height would change. */}
        <button
          type="button"
          onClick={onPaste}
          style={{ visibility: hasPaste ? "visible" : "hidden" }}
          className="shrink-0 font-semibold text-th-accent hover:underline"
        >
          {t("equalizer.paste.title")}
        </button>
      </div>
      <div className="mt-1.5">
        <OpraCredit />
      </div>
    </div>
  );
}
