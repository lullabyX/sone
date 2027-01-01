import {
  useCallback,
  useLayoutEffect,
  useRef,
  useState,
  type RefObject,
} from "react";
import { useTranslation } from "react-i18next";
import type { Band, EqState, OutputView, Taste } from "../../api/equalizer";
import { useEqActions } from "../../hooks/useEqualizer";
import Toggle from "../Toggle";
import EqCurve from "./EqCurve";
import { hasCorrection, outputName } from "./eqText";
import HoldButton from "./HoldButton";
import PresetCard from "./PresetCard";
import TasteActions from "./TasteActions";
import { useStatusText } from "./useStatusText";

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

export default function MainView({ state, opener }: MainViewProps) {
  const { t } = useTranslation("player");
  const { setOn, dragTaste, setTaste, flushTaste } = useEqActions();
  const { current, presets, canTellOutputs, sharedPorts } = state;
  const { key, on } = current;
  const preset = presets.find((p) => p.id === current.preset) ?? null;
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
        <OnSwitch on={on} onChange={(isOn) => void setOn(key, isOn)} />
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
          preset?.kind === "headphones" && preset.hasOtherVersions !== false
            ? opener("versions")
            : undefined
        }
      />
      <Legend isCorrecting={hasCorrection(preset)} className={dimmed} />
      {/* No fade: while one runs, WebKitGTK draws the curve a pixel off. */}
      <div
        ref={slotRef}
        className={`min-h-[104px] ${isOriginal ? "opacity-25" : dimmed}`}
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
          isOn={on}
          disabled={!state.canHold}
          isShortGap={on && state.quieterDb > 0}
          onHeard={setIsOriginal}
        />
        {openEditor && (
          <button
            type="button"
            data-opens="editor"
            onClick={openEditor}
            className="shrink-0 text-[12px] font-semibold text-th-accent hover:underline"
          >
            {hasCorrection(preset)
              ? t("equalizer.editCorrection")
              : t("equalizer.advancedEditor")}
          </button>
        )}
      </div>
    </>
  );
}

interface LegendProps {
  isCorrecting: boolean;
  className: string;
}

/** What the grey and the accent line of the curve are. */
function Legend({ isCorrecting, className }: LegendProps) {
  const { t } = useTranslation("player");
  const sample = "shrink-0 w-3.5 h-0.5 rounded-full";
  return (
    <p
      data-legend
      className={`shrink-0 -mb-2 flex flex-wrap items-center justify-center gap-x-4 text-[12px] leading-[18px] text-th-text-muted ${className}`}
    >
      {isCorrecting && (
        <span className="flex items-center gap-1.5">
          <span aria-hidden="true" className={`${sample} bg-th-text-muted`} />
          {t("equalizer.correction")}
        </span>
      )}
      <span className="flex items-center gap-1.5">
        <span aria-hidden="true" className={`${sample} bg-th-accent`} />
        {t("equalizer.yourChanges")}
      </span>
    </p>
  );
}

interface OnSwitchProps {
  on: boolean;
  onChange: (isOn: boolean) => void;
}

/** The equalizer on one output. */
export function OnSwitch({ on, onChange }: OnSwitchProps) {
  const { t } = useTranslation("player");
  return (
    <button
      type="button"
      role="switch"
      aria-checked={on}
      aria-label={t("equalizer.title")}
      onClick={() => onChange(!on)}
      className="shrink-0 rounded-full"
    >
      <Toggle on={on} />
    </button>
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
