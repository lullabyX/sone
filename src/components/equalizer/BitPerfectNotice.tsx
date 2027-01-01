import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { usePlaybackActions } from "../../hooks/usePlaybackActions";

/** All there is to see in bit-perfect mode. */
export default function BitPerfectNotice({ heading }: { heading: ReactNode }) {
  const { t } = useTranslation("player");
  const { setBitPerfect } = usePlaybackActions();
  return (
    <>
      {heading}
      <div className="flex flex-col items-center gap-1 px-2 py-4 text-center">
        <p className="text-[14px] font-semibold text-th-text-primary">
          {t("equalizer.bitPerfect.title")}
        </p>
        <p className="text-[12px] text-th-text-muted">
          {t("equalizer.bitPerfect.reason")}
        </p>
        <button
          type="button"
          onClick={() => void setBitPerfect(false)}
          className="mt-3 h-9 px-4 rounded-lg text-[13px] font-medium bg-th-button text-th-text-primary hover:bg-th-button-hover transition-colors duration-150"
        >
          {t("equalizer.bitPerfect.turnOff")}
        </button>
      </div>
    </>
  );
}
