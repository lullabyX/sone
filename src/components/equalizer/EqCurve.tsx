import {
  memo,
  useCallback,
  useEffect,
  useLayoutEffect,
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
  onChange: (taste: Taste) => void;
  /** A drag or a double click ended. */
  onCommit: () => void;
  /** A drag was cancelled; `onChange` got the old dots back before. */
  onCancel: () => void;
  /** With the names under the curve. */
  heightPx: number;
}

const NAMES_PX = 20;
const RANGE_DB = 13;
const MAX_DB = 10;
const STEP_DB = 0.5;
/** How far from a dot a click still takes it. */
const REACH_PX = 36;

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
  const { correction, disabled, heightPx } = props;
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
    let y = fromY;
    let frame: number | null = null;

    const follow = () => {
      frame = null;
      const gain = toStep(before[dot] + (fromY - y) * dbPerPx);
      if (gain === drag.taste[dot]) return;
      drag.taste = withDot(before, dot, gain);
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
        const { onChange, onCommit, onCancel } = latest.current;
        if (drag.taste === before) return;
        if (how === "cancel") {
          onChange(before);
          onCancel();
        } else onCommit();
        drawTaste();
      },
    };
    dragRef.current = drag;
    boxRef.current?.setAttribute("data-dragging", "");
    dotRefs.current[dot]?.focus({ preventScroll: true });

    const { signal } = listeners;
    const onMove = (ev: PointerEvent) => {
      if (ev.pointerId !== pointerId) return;
      if (ev.buttons === 0) return drag.end("commit");
      y = ev.clientY;
      frame ??= requestAnimationFrame(follow);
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
    const dot = disabled ? -1 : dotAt(e);
    if (dot < 0 || props.taste[dot] === 0) return;
    props.onChange(withDot(props.taste, dot, 0));
    props.onCommit();
  };

  const onDotKey = (e: KeyboardEvent, dot: number) => {
    if (disabled || e.ctrlKey || e.altKey || e.metaKey || e.shiftKey) return;
    const step = STEPS[e.key];
    if (step === undefined && e.key !== "Delete") return;
    e.preventDefault();
    if (dragRef.current) return;
    const old = props.taste[dot];
    const gain = step === undefined ? 0 : toStep(old + step);
    if (gain !== old) props.onChange(withDot(props.taste, dot, gain));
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
            onKeyDown={(e) => onDotKey(e, i)}
            className={`group absolute -left-[9px] -mt-[9px] w-[18px] h-[18px] rounded-full bg-th-text-primary border-2 border-th-surface outline-none focus-visible:outline-2 focus-visible:outline-th-accent before:absolute before:-inset-3 ${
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
              className="absolute bottom-full left-1/2 -translate-x-1/2 mb-1 px-1 rounded bg-th-surface text-[12px] leading-[18px] font-medium tabular-nums whitespace-nowrap text-th-text-primary pointer-events-none opacity-0 group-focus:opacity-100"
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
