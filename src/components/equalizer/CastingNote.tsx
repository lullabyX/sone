import { useTranslation } from "react-i18next";
import { useAtomValue } from "jotai";
import { castTargetAtom } from "../../atoms/cast";

/** The equalizer belongs to this computer's outputs, so a cast plays without
 *  it. Presets can still be edited meanwhile. */
export default function CastingNote() {
  const { t } = useTranslation("common");
  if (!useAtomValue(castTargetAtom)) return null;
  return (
    <p className="shrink-0 -mt-1 text-[12px] leading-4 text-th-text-primary break-words">
      {t("output.notUsedCasting")}
    </p>
  );
}
