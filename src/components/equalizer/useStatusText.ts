import { useTranslation } from "react-i18next";
import { useAtomValue } from "jotai";
import type { EqState } from "../../api/equalizer";
import { castTargetAtom } from "../../atoms/cast";
import { currentVideoAtom } from "../../atoms/video";
import { outputName } from "./eqText";

/** One line about what is heard, or nothing. */
export function useStatusText({
  status,
  next,
  quieterDb,
}: EqState): string | null {
  const { t } = useTranslation("player");
  const hasVideo = useAtomValue(currentVideoAtom) !== null;
  const casting = useAtomValue(castTargetAtom) !== null;
  if (casting) return null;
  if (hasVideo) return t("equalizer.video");
  if (status === "afterTrack") return t("equalizer.afterTrack");
  if (next) return t("equalizer.nextOutput", { output: outputName(next) });
  const db = Math.round(quieterDb);
  return db >= 1 ? t("equalizer.quieter", { db }) : null;
}
