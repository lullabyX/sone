import { memo, type Ref } from "react";
import { useTranslation } from "react-i18next";
import { atom, useAtom, useAtomValue } from "jotai";
import { SlidersHorizontal } from "lucide-react";
import { castTargetAtom } from "../../atoms/cast";
import { eqStateAtom, eqWindowAtom } from "../../atoms/equalizer";
import { isPlayingAtom } from "../../atoms/playback";
import { clickWithoutFocus, keepSpaceOnButtons } from "./focus";
import { useAcrossSongs } from "./useAcrossSongs";

const changingAtom = atom((get) => !!get(eqStateAtom)?.changing);
/** Off or flat it takes nothing away, so then this isn't a gap. */
const wouldChangeAtom = atom((get) => (get(eqStateAtom)?.quieterDb ?? 0) > 0);

/** The equalizer changes the sound. Stays true between two songs, when
 *  nothing plays for a moment. */
function useIsChanging(): boolean {
  const isPlaying = useAtomValue(isPlayingAtom);
  const wouldChange = useAtomValue(wouldChangeAtom);
  const isChanging = useAtomValue(changingAtom) || (wouldChange && isPlaying);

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
  const { t } = useTranslation(["player", "common"]);
  const casting = useAtomValue(castTargetAtom) !== null;
  const isChanging = useIsChanging();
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
      title={
        casting ? `${label} · ${t("common:output.notUsedCasting")}` : label
      }
      className={`transition-colors duration-150 ${
        isChanging && !casting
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
