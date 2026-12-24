import { memo, type Ref } from "react";
import { useTranslation } from "react-i18next";
import { useAtom, useAtomValue } from "jotai";
import { SlidersHorizontal } from "lucide-react";
import { eqStateAtom, eqWindowAtom } from "../../atoms/equalizer";
import { isPlayingAtom } from "../../atoms/playback";
import { clickWithoutFocus, keepSpaceOnButtons } from "./focus";
import { useAcrossSongs } from "./useAcrossSongs";

/** The equalizer changes the sound. Stays true between two songs, when
 *  nothing plays for a moment. */
function useIsChanging(): boolean {
  const state = useAtomValue(eqStateAtom);
  const isPlaying = useAtomValue(isPlayingAtom);
  // Off or flat it takes nothing away, so then this isn't a gap.
  const wouldChange = (state?.quieterDb ?? 0) > 0;
  const isChanging = !!state?.changing || (wouldChange && isPlaying);

  // While a paused song is skipped or a busy device tried again, nothing counts
  // as playing. The light stays on then, but doesn't come on.
  const wasChanging = useAcrossSongs(isChanging);
  return isChanging || (wouldChange && wasChanging);
}

const EqButton = memo(function EqButton({
  ref,
}: {
  ref?: Ref<HTMLButtonElement>;
}) {
  const { t } = useTranslation("player");
  const [eqWindow, setEqWindow] = useAtom(eqWindowAtom);
  const isOpen = eqWindow !== "closed";
  const label = t("equalizer.title");

  return (
    <button
      ref={ref}
      type="button"
      onMouseDown={clickWithoutFocus}
      onKeyDown={keepSpaceOnButtons}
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
