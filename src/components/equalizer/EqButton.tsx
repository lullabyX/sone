import { memo, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { useAtom, useAtomValue } from "jotai";
import { SlidersHorizontal } from "lucide-react";
import { eqStateAtom, eqWindowAtom } from "../../atoms/equalizer";
import { isPlayingAtom } from "../../atoms/playback";

const BETWEEN_SONGS_MS = 1000;

/** The equalizer changes the sound. Stays true between two songs, when
 *  nothing plays for a moment. */
function useIsChanging(): boolean {
  const state = useAtomValue(eqStateAtom);
  const isPlaying = useAtomValue(isPlayingAtom);
  // Off or flat it takes nothing away, so then this isn't a gap.
  const wouldChange = (state?.quieterDb ?? 0) > 0;
  const isChanging = !!state?.changing || (wouldChange && isPlaying);

  // Skipping a paused song also ends in one that plays.
  const [justChanged, setJustChanged] = useState(isChanging);
  if (isChanging && !justChanged) setJustChanged(true);
  useEffect(() => {
    if (isChanging) return;
    const timer = setTimeout(() => setJustChanged(false), BETWEEN_SONGS_MS);
    return () => clearTimeout(timer);
  }, [isChanging]);

  return isChanging || (wouldChange && justChanged);
}

const EqButton = memo(function EqButton() {
  const { t } = useTranslation("player");
  const [eqWindow, setEqWindow] = useAtom(eqWindowAtom);
  const isOpen = eqWindow !== "closed";
  const label = t("equalizer.title");

  return (
    <button
      type="button"
      onClick={() => setEqWindow(isOpen ? "closed" : "panel")}
      aria-expanded={isOpen}
      aria-label={label}
      title={label}
      className={`transition-colors duration-150 ${
        useIsChanging()
          ? "text-th-accent"
          : isOpen
            ? "text-th-text-primary"
            : "text-th-text-faint hover:text-th-text-primary"
      }`}
    >
      <SlidersHorizontal size={16} strokeWidth={2} />
    </button>
  );
});

export default EqButton;
