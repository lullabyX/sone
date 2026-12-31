import {
  memo,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  type KeyboardEvent,
  type MouseEvent,
  type PointerEvent as ReactPointerEvent,
} from "react";
import { useTranslation } from "react-i18next";
import type { Band, Taste } from "../../api/equalizer";
import { rootZoom } from "../../lib/containerColumns";
import { DISMISS_PRIORITY, registerDismissable } from "../../lib/dismissStack";
import { curvePath, dbToY, DOTS, freqToX } from "../../lib/eqCurve";
import { formatGain } from "./eqText";

interface EqCurveProps {
  correction: Band[];
  taste: Taste;
  disabled: boolean;
  /** A step of a drag. It shows by itself, so `taste` can wait for the end. */
  onChange: (taste: Taste) => void;
  /** The dots after a drag, a key or a double click. */
  onCommit: (taste: Taste) => void;
  /** The dots from before a drag that was cancelled. */
  onCancel: (taste: Taste) => void;
  /** With the names under the curve. */
  heightPx: number;
}

const NAMES_PX = 20;
const RANGE_DB = 13;
const MAX_DB = 10;
/** Lines that show how strong a change is. */
const SCALE_DB = [6, -6];
const STEP_DB = 0.5;
/** How far from a dot a click still takes it. */
const REACH_PX = 36;
/** A hand can move that much while it clicks. */
const STILL_PX = 3;

const STEPS: Record<string, number | undefined> = {
  ArrowUp: STEP_DB,
  ArrowRight: STEP_DB,
  ArrowDown: -STEP_DB,
  ArrowLeft: -STEP_DB,
};

const toStep = (db: number) =>
  Math.max(-MAX_DB, Math.min(MAX_DB, Math.round(db / STEP_DB) * STEP_DB));

const withDot = (taste: Taste, dot: number, gain: number) =>
  taste.map((old, i) => (i === dot ? gain : old)) as Taste;

interface Drag {
  taste: Taste;
  end: (how: "commit" | "cancel" | "drop") => void;
}

/** The correction in grey and the taste curve with its five dots. What moves is
 *  drawn by hand, once per frame, so a drag needs no render. */
export default memo(function EqCurve(props: EqCurveProps) {
  const { disabled, heightPx } = props;
  // Every state of the backend brings new arrays, mostly with the same bands.
  const bandsText = JSON.stringify(props.correction);
  const correction = useMemo(
    () => JSON.parse(bandsText) as Band[],
    [bandsText],
  );
  const { t } = useTranslation("player");
  const latest = useRef(props);
  const boxRef = useRef<HTMLDivElement>(null);
  const correctionRef = useRef<SVGPathElement>(null);
  const lineRef = useRef<SVGPathElement>(null);
  const areaRef = useRef<SVGPathElement>(null);
  const dotRefs = useRef<(HTMLDivElement | null)[]>([]);
  const valueRefs = useRef<(HTMLSpanElement | null)[]>([]);
  const nameRefs = useRef<(HTMLSpanElement | null)[]>([]);
  const widthRef = useRef(0);
  const dragRef = useRef<Drag | null>(null);
  /** Presses in a row on the curve that didn't move a dot. */
  const stillRef = useRef(0);
  const plotPx = heightPx - NAMES_PX;

  const drawTaste = useCallback(() => {
    const h = latest.current.heightPx - NAMES_PX;
    const w = widthRef.current;
    const taste = dragRef.current?.taste ?? latest.current.taste;
    const bands = DOTS.map(({ shape, freq, q }, i) => ({
      shape,
      freq,
      q,
      gain: taste[i],
    }));
    const line = curvePath(bands, w, h, RANGE_DB);
    lineRef.current?.setAttribute("d", line);
    areaRef.current?.setAttribute(
      "d",
      line && `${line}L${w},${h / 2}L0,${h / 2}Z`,
    );
    taste.forEach((gain, i) => {
      const text = formatGain(gain);
      const dot = dotRefs.current[i];
      if (dot) {
        dot.style.top = `${dbToY(gain, h, RANGE_DB)}px`;
        dot.setAttribute("aria-valuenow", String(gain));
        dot.setAttribute("aria-valuetext", text);
      }
      const value = valueRefs.current[i];
      if (value) value.textContent = text;
    });
  }, []);

  useLayoutEffect(() => {
    latest.current = props;
    drawTaste();
  });

  useLayoutEffect(() => {
    const box = boxRef.current;
    if (!box) return;
    const measure = () => {
      widthRef.current = box.clientWidth;
      const line = correction.length
        ? curvePath(correction, box.clientWidth, plotPx, RANGE_DB)
        : "";
      correctionRef.current?.setAttribute("d", line);
      // Under its dot, but not beyond the ends of the curve.
      nameRefs.current.forEach((name, i) => {
        if (!name) return;
        const x = freqToX(DOTS[i].drawAt, box.clientWidth);
        const half = name.offsetWidth / 2;
        const shift = Math.max(
          half - x,
          Math.min(0, box.clientWidth - x - half),
        );
        name.style.left = `${shift}px`;
      });
      drawTaste();
    };
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    observer.observe(box);
    return () => observer.disconnect();
    // The names have other widths in another language.
  }, [correction, plotPx, drawTaste, t]);

  useEffect(() => {
    if (disabled) dragRef.current?.end("commit");
  }, [disabled]);
  useEffect(() => () => dragRef.current?.end("drop"), []);
  useEffect(() => {
    const onPress = (e: Event) => {
      if (!boxRef.current?.contains(e.target as Node)) stillRef.current = 0;
    };
    window.addEventListener("pointerdown", onPress, true);
    return () => window.removeEventListener("pointerdown", onPress, true);
  }, []);

  /** The dot that was hit or is the nearest within reach, or -1. */
  const dotAt = (e: MouseEvent): number => {
    const hit = dotRefs.current.findIndex((d) => d?.contains(e.target as Node));
    if (hit >= 0 || !boxRef.current) return hit;
    // Both are in window px, the curve is in layout px.
    const rect = boxRef.current.getBoundingClientRect();
    const x = (e.clientX - rect.left) / rootZoom();
    const y = (e.clientY - rect.top) / rootZoom();
    const distances = DOTS.map(({ drawAt }, i) =>
      Math.hypot(
        x - freqToX(drawAt, widthRef.current),
        y - dbToY(props.taste[i], plotPx, RANGE_DB),
      ),
    );
    const nearest = Math.min(...distances);
    return nearest <= REACH_PX ? distances.indexOf(nearest) : -1;
  };

  const startDrag = (e: ReactPointerEvent) => {
    if (disabled || e.button !== 0 || dragRef.current) return;
    const dot = dotAt(e);
    if (dot < 0) return;
    const { pointerId, clientY: fromY } = e;
    const before = props.taste;
    const dbPerPx = (2 * RANGE_DB) / plotPx / rootZoom();
    // So the first step comes right after that, on a low curve too.
    const slack = Math.max(0, STILL_PX - STEP_DB / 2 / dbPerPx);
    let y = fromY;
    let frame: number | null = null;

    const follow = () => {
      const up = fromY - y;
      const gain =
        Math.abs(up) <= STILL_PX
          ? before[dot]
          : toStep(before[dot] + (up - Math.sign(up) * slack) * dbPerPx);
      if (gain === drag.taste[dot]) return false;
      drag.taste = withDot(before, dot, gain);
      return true;
    };
    const nextFrame = () => {
      frame = null;
      if (!follow()) return;
      drawTaste();
      latest.current.onChange(drag.taste);
    };
    const listeners = new AbortController();
    const offEscape = registerDismissable(DISMISS_PRIORITY.equalizer, () =>
      drag.end("cancel"),
    );
    const drag: Drag = {
      taste: before,
      end(how) {
        if (dragRef.current !== drag) return;
        if (frame !== null) cancelAnimationFrame(frame);
        listeners.abort();
        offEscape();
        if (how === "commit") follow();
        dragRef.current = null;
        boxRef.current?.removeAttribute("data-dragging");
        dotRefs.current[dot]?.removeAttribute("data-held");
        const { onCommit, onCancel } = latest.current;
        if (drag.taste === before) return;
        stillRef.current = 0;
        if (how === "cancel") onCancel(before);
        else onCommit(drag.taste);
        drawTaste();
      },
    };
    dragRef.current = drag;
    stillRef.current++;
    boxRef.current?.setAttribute("data-dragging", "");
    // Its value stays while the pointer is beyond the dot's reach.
    dotRefs.current[dot]?.setAttribute("data-held", "");
    // Without a ring until a key is pressed.
    const options = { preventScroll: true, focusVisible: false };
    dotRefs.current[dot]?.focus(options);

    const { signal } = listeners;
    const onMove = (ev: PointerEvent) => {
      if (ev.pointerId !== pointerId) return;
      // The release was missed, or another button is still down.
      if (!(ev.buttons & 1)) return drag.end("commit");
      y = ev.clientY;
      frame ??= requestAnimationFrame(nextFrame);
    };
    const onUp = (ev: PointerEvent) => {
      if (ev.pointerId !== pointerId) return;
      y = ev.clientY;
      drag.end("commit");
    };
    const stop = () => drag.end("commit");
    window.addEventListener("pointermove", onMove, { signal });
    window.addEventListener("pointerup", onUp, { signal });
    window.addEventListener("pointercancel", stop, { signal });
    window.addEventListener("blur", stop, { signal });
  };

  const resetDot = (e: MouseEvent) => {
    // The web view also counts a press that moved the dot, or was elsewhere.
    if (stillRef.current < 2) return;
    const dot = disabled ? -1 : dotAt(e);
    if (dot < 0 || props.taste[dot] === 0) return;
    props.onCommit(withDot(props.taste, dot, 0));
  };

  const onDotKey = (e: KeyboardEvent, dot: number) => {
    if (disabled || e.ctrlKey || e.altKey || e.metaKey || e.shiftKey) return;
    const step = STEPS[e.key];
    if (step === undefined && e.key !== "Delete") return;
    e.preventDefault();
    if (dragRef.current) return;
    const old = props.taste[dot];
    const gain = step === undefined ? 0 : toStep(old + step);
    if (gain !== old) props.onCommit(withDot(props.taste, dot, gain));
  };

  return (
    <div
      ref={boxRef}
      role="group"
      aria-label={t("equalizer.shapeHint")}
      onPointerDown={startDrag}
      // The dot took the focus already.
      onMouseDown={(e) => dragRef.current && e.preventDefault()}
      onDoubleClick={resetDot}
      className="group/curve relative w-full touch-none data-dragging:cursor-grabbing"
      style={{ height: heightPx }}
    >
      <div aria-hidden="true" data-scale>
        {SCALE_DB.map((db) => (
          <div
            key={db}
            className="absolute inset-x-0 h-px bg-th-border-subtle"
            style={{ top: dbToY(db, plotPx, RANGE_DB) }}
          />
        ))}
      </div>
      <div
        className="absolute inset-x-0 h-px bg-th-slider-track"
        style={{ top: plotPx / 2 }}
      />
      <svg
        aria-hidden="true"
        className="absolute inset-x-0 top-0 w-full"
        style={{ height: plotPx }}
        fill="none"
        strokeLinejoin="round"
      >
        <path
          ref={correctionRef}
          data-line="correction"
          className="stroke-th-text-muted"
          style={{ strokeWidth: "var(--icon-stroke-2)" }}
        />
        <path ref={areaRef} className="fill-th-accent" fillOpacity="0.12" />
        <path
          ref={lineRef}
          data-line="taste"
          className="stroke-th-accent"
          style={{ strokeWidth: "var(--icon-stroke-3)" }}
        />
      </svg>
      {/* Over the curves, with an edge that keeps them readable there. */}
      <div
        aria-hidden="true"
        data-scale-names
        className="pointer-events-none text-[11px] leading-4 text-th-text-muted [text-shadow:0_0_2px_var(--th-bg-surface),0_0_2px_var(--th-bg-surface),0_0_3px_var(--th-bg-surface)]"
      >
        {SCALE_DB.map((db) => (
          <span
            key={db}
            // Right of the first dot, which would cover it at the edge.
            className="absolute left-[11%] -translate-y-full whitespace-nowrap"
            style={{ top: dbToY(db, plotPx, RANGE_DB) }}
          >
            {`${db > 0 ? "+" : ""}${db} dB`}
          </span>
        ))}
      </div>
      {DOTS.map(({ name, drawAt }, i) => (
        <div
          key={name}
          className="absolute top-0"
          style={{ left: `${freqToX(drawAt, 100)}%` }}
        >
          <div
            ref={(el) => {
              dotRefs.current[i] = el;
            }}
            role="slider"
            tabIndex={disabled ? -1 : 0}
            aria-label={t(`equalizer.dots.${name}`)}
            aria-orientation="vertical"
            aria-valuemin={-MAX_DB}
            aria-valuemax={MAX_DB}
            aria-disabled={disabled}
            // With the value, which the tip covers.
            title={
              !disabled && props.taste[i] !== 0
                ? [formatGain(props.taste[i]), t("equalizer.dotReset")].join(
                    " · ",
                  )
                : undefined
            }
            onKeyDown={(e) => onDotKey(e, i)}
            className={`group absolute -left-[9px] -mt-[9px] w-[18px] h-[18px] rounded-full bg-th-text-primary border-2 border-th-surface outline-none focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-th-accent before:absolute before:-inset-3 ${
              disabled
                ? ""
                : "cursor-grab group-data-dragging/curve:cursor-grabbing"
            }`}
          >
            <span
              ref={(el) => {
                valueRefs.current[i] = el;
              }}
              aria-hidden="true"
              className="absolute bottom-full left-1/2 -translate-x-1/2 mb-1 px-1 rounded bg-th-surface text-[12px] leading-[18px] font-medium tabular-nums whitespace-nowrap text-th-text-primary pointer-events-none opacity-0 group-hover:opacity-100 group-focus-visible:opacity-100 group-data-held:opacity-100"
            />
          </div>
          <span
            ref={(el) => {
              nameRefs.current[i] = el;
            }}
            aria-hidden="true"
            className="absolute left-0 -translate-x-1/2 text-[11px] leading-[16px] whitespace-nowrap text-th-text-muted"
            style={{ top: plotPx + NAMES_PX - 16 }}
          >
            {t(`equalizer.dots.${name}`)}
          </span>
        </div>
      ))}
    </div>
  );
});
