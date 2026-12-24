import {
  useCallback,
  useLayoutEffect,
  useRef,
  useState,
  type RefObject,
} from "react";
import { useTranslation } from "react-i18next";
import { useAtomValue } from "jotai";
import type { Band, EqState, OutputView, Taste } from "../../api/equalizer";
import { knownModelsAtom } from "../../atoms/equalizer";
import { currentVideoAtom } from "../../atoms/video";
import { useEqActions } from "../../hooks/useEqualizer";
import Toggle from "../Toggle";
import EqCurve from "./EqCurve";
import { outputName } from "./eqText";
import HoldButton from "./HoldButton";
import PresetCard from "./PresetCard";
import TasteActions from "./TasteActions";

export type EqView = "main" | "change" | "versions" | "question" | "paste";

interface MainViewProps {
  state: EqState;
  /** Undefined for what can't be opened; its control isn't shown then. */
  opener: (to: Exclude<EqView, "main"> | "editor") => (() => void) | undefined;
}

const NO_BANDS: Band[] = [];
const CURVE_PX = 200;
const lineClass = "truncate text-[12px] leading-[18px] text-th-text-muted";

/** The curve gives way first when the window is short. */
function useCurveHeight(): [RefObject<HTMLDivElement | null>, number] {
  const ref = useRef<HTMLDivElement>(null);
  const [height, setHeight] = useState(CURVE_PX);
  useLayoutEffect(() => {
    const slot = ref.current;
    if (!slot) return;
    const measure = () => setHeight(slot.clientHeight || CURVE_PX);
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    observer.observe(slot);
    return () => observer.disconnect();
  }, []);
  return [ref, height];
}

/** One line about what is heard, or nothing. */
function useStatusText({ status, next, quieterDb }: EqState): string | null {
  const { t } = useTranslation("player");
  const hasVideo = useAtomValue(currentVideoAtom) !== null;
  if (hasVideo) return t("equalizer.video");
  if (status === "afterTrack") return t("equalizer.afterTrack");
  if (next) return t("equalizer.nextOutput", { output: outputName(next) });
  const db = Math.round(quieterDb);
  return db >= 1 ? t("equalizer.quieter", { db }) : null;
}

export default function MainView({ state, opener }: MainViewProps) {
  const { t } = useTranslation("player");
  const { setOn, dragTaste, setTaste, flushTaste } = useEqActions();
  const { current, presets, canTellOutputs, sharedPorts } = state;
  const { key, on } = current;
  const preset = presets.find((p) => p.id === current.preset) ?? null;
  const known = useAtomValue(knownModelsAtom);
  const isOnlyVersion =
    !!preset && known[preset.id]?.model.versions.length === 1;
  const [slotRef, curvePx] = useCurveHeight();
  const [isOriginal, setIsOriginal] = useState(false);
  const statusText = useStatusText(state);
  const onDrag = useCallback(
    (taste: Taste) => dragTaste(key, taste),
    [key, dragTaste],
  );
  const onSet = useCallback(
    (taste: Taste) => {
      setTaste(key, taste);
      flushTaste();
    },
    [key, setTaste, flushTaste],
  );
  const openEditor = opener("editor");
  const dimmed = on ? "" : "opacity-40";

  return (
    <>
      <div className="shrink-0 flex items-center justify-between gap-3">
        <Heading output={current} />
        <button
          type="button"
          role="switch"
          aria-checked={on}
          aria-label={t("equalizer.title")}
          onClick={() => void setOn(key, !on)}
          className="shrink-0 rounded-full"
        >
          <Toggle on={on} />
        </button>
      </div>
      {(!canTellOutputs || sharedPorts) && (
        <p className="shrink-0 -mt-2 text-[12px] leading-4 text-th-text-muted">
          {canTellOutputs
            ? t("equalizer.sharedPorts")
            : t("equalizer.sharedByAll")}
        </p>
      )}
      <PresetCard
        preset={preset}
        hasPresets={presets.length > 0}
        onChange={opener("change")}
        onVersions={
          preset?.kind === "headphones" && !isOnlyVersion
            ? opener("versions")
            : undefined
        }
      />
      <div
        ref={slotRef}
        className={`min-h-[104px] transition-opacity duration-150 ${isOriginal ? "opacity-25" : dimmed}`}
        style={{ flex: `0 1 ${CURVE_PX}px` }}
      >
        <EqCurve
          key={key}
          correction={preset?.bands ?? NO_BANDS}
          taste={current.taste}
          disabled={!on}
          onChange={onDrag}
          onCommit={onSet}
          onCancel={onSet}
          heightPx={curvePx}
        />
      </div>
      {/* Both lines keep their place, so nothing jumps during a drag. */}
      <div className={`shrink-0 -mt-1 text-center ${dimmed}`}>
        <div className="flex h-7 items-center justify-center">
          {on && current.tasteMoved ? (
            <TasteActions key={key} output={current} preset={preset} />
          ) : (
            on && <p className={lineClass}>{t("equalizer.shapeHint")}</p>
          )}
        </div>
        <p className={`h-[18px] ${lineClass}`}>{statusText}</p>
      </div>
      <div className="shrink-0 flex items-center gap-4">
        <HoldButton
          output={key}
          delayMs={state.delayMs}
          disabled={!state.canHold}
          isShortGap={on && state.quieterDb > 0}
          onHeard={setIsOriginal}
        />
        {openEditor && (
          <button
            type="button"
            onClick={openEditor}
            className="shrink-0 text-[12px] font-semibold text-th-accent hover:underline"
          >
            {preset
              ? t("equalizer.editCorrection")
              : t("equalizer.advancedEditor")}
          </button>
        )}
      </div>
    </>
  );
}

interface HeadingProps {
  title?: string;
  output?: OutputView;
}

/** "Equalizer", or another title, and the output it is for, if known. */
export function Heading({ title, output }: HeadingProps) {
  const { t } = useTranslation("player");
  const name = output && outputName(output);
  return (
    <div className="min-w-0">
      <h2 className="text-[15px] leading-5 font-semibold text-th-text-primary">
        {title ?? t("equalizer.title")}
      </h2>
      {name && (
        <p
          title={name}
          className="truncate text-[12px] leading-[18px] text-th-text-muted"
        >
          {output.key === "default"
            ? name
            : t("equalizer.forOutput", { output: name })}
        </p>
      )}
    </div>
  );
}
