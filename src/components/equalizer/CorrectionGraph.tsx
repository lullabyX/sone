import {
  memo,
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type MouseEvent,
  type PointerEvent as ReactPointerEvent,
} from "react";
import { useTranslation } from "react-i18next";
import type { Band } from "../../api/equalizer";
import { rootZoom } from "../../lib/containerColumns";
import { DISMISS_PRIORITY, registerDismissable } from "../../lib/dismissStack";
import { curvePath, dbToY, freqToX, rangeFor } from "../../lib/eqCurve";
import { fit } from "./bandFields";
import type { Place } from "./useBandEdits";

interface CorrectionGraphProps {
  bands: Band[];
  marked: number | null;
  disabled: boolean;
  /** The output that plays. A drag ends when it changes. */
  playingOn: string;
  /** Goes up when the dragged point isn't there any more. */
  lostDrags: number;
  /** The pointer is near this point, or near none. */
  onPoint: (index: number | null) => void;
  /** Gives the adjustment as it is before. */
  onDragStart: (index: number) => Band;
  /** A step of a drag. It shows by itself, so `bands` can wait for the end. */
  onDrag: (index: number, place: Place) => void;
  onDragEnd: () => void;
}

const LOWEST = 20;
const HIGHEST = 20000;
/** How far from a point a click still takes it. */
const REACH_PX = 24;
/** A drag up or down keeps the frequency. */
const SIDEWAYS_PX = 4;
const LINES_HZ = [50, 100, 200, 500, 1000, 2000, 5000, 10000];
const NAMES: Partial<Record<number, string>> = {
  100: "100 Hz",
  1000: "1 kHz",
  10000: "10 kHz",
};

const xOf = ({ freq }: Band, w: number) =>
  freqToX(Math.max(LOWEST, Math.min(HIGHEST, freq)), w);
/** The scale waits for the end of a drag, so a gain can be outside it. */
const yOf = ({ gain }: Band, h: number, range: number) =>
  dbToY(Math.max(-range, Math.min(range, gain)), h, range);

interface Drag {
  index: number;
  /** Null until it is moved. */
  place: Place | null;
  end: (how: "commit" | "cancel" | "drop") => void;
}

/** The sum of the adjustments in grey, with a point for each. What moves is
 *  drawn by hand, once per frame, so a drag needs no render. */
export default memo(function CorrectionGraph(props: CorrectionGraphProps) {
  const { bands, marked, disabled, playingOn, lostDrags, onPoint } = props;
  const { t } = useTranslation("player");
  const [range, setRange] = useState(() => rangeFor(bands));
  const fitting = rangeFor(bands, range);
  const [isDragging, setIsDragging] = useState(false);
  if (fitting !== range && !isDragging) setRange(fitting);

  const latest = useRef({ ...props, range });
  const boxRef = useRef<HTMLDivElement>(null);
  const lineRef = useRef<SVGPathElement>(null);
  const areaRef = useRef<SVGPathElement>(null);
  const markedRef = useRef<SVGPathElement>(null);
  const pointRefs = useRef<(HTMLDivElement | null)[]>([]);
  const dragRef = useRef<Drag | null>(null);

  const draw = useCallback(() => {
    const box = boxRef.current;
    if (!box) return;
    const { range } = latest.current;
    const { index = null, place } = dragRef.current ?? {};
    const bands = latest.current.bands.map((b, i) =>
      i === index ? { ...b, ...place } : b,
    );
    const marked = index ?? latest.current.marked;
    const { clientWidth: w, clientHeight: h } = box;
    const line = bands.length ? curvePath(bands, w, h, range) : "";
    lineRef.current?.setAttribute("d", line);
    areaRef.current?.setAttribute(
      "d",
      line && `${line}L${w},${h / 2}L0,${h / 2}Z`,
    );
    const own = marked === null ? undefined : bands[marked];
    markedRef.current?.setAttribute(
      "d",
      own ? curvePath([own], w, h, range) : "",
    );
    bands.forEach((band, i) => {
      const point = pointRefs.current[i];
      if (!point) return;
      point.style.left = `${xOf(band, 100)}%`;
      point.style.top = `${yOf(band, 100, range)}%`;
    });
  }, []);

  useLayoutEffect(() => {
    latest.current = { ...props, range };
    draw();
  });
  useLayoutEffect(() => {
    const box = boxRef.current;
    if (!box || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(draw);
    observer.observe(box);
    return () => observer.disconnect();
  }, [draw]);
  useEffect(() => {
    dragRef.current?.end("commit");
  }, [disabled, playingOn]);
  // Its number could belong to another point now.
  useLayoutEffect(() => {
    dragRef.current?.end("drop");
  }, [bands.length, lostDrags]);
  useEffect(() => () => dragRef.current?.end("commit"), []);

  /** The point nearest to the pointer, or null if none is within reach. */
  const pointAt = (e: MouseEvent): number | null => {
    const box = boxRef.current;
    if (!box) return null;
    // Both are in window px, the graph is in layout px.
    const rect = box.getBoundingClientRect();
    const x = (e.clientX - rect.left) / rootZoom();
    const y = (e.clientY - rect.top) / rootZoom();
    const distances = bands.map((band) =>
      Math.hypot(
        x - xOf(band, box.clientWidth),
        y - yOf(band, box.clientHeight, range),
      ),
    );
    const nearest = Math.min(...distances);
    if (nearest > REACH_PX) return null;
    // Of two on the same spot, the one that is marked.
    return marked !== null && distances[marked] === nearest
      ? marked
      : distances.indexOf(nearest);
  };

  const startDrag = (e: ReactPointerEvent) => {
    const box = boxRef.current;
    if (disabled || !box || e.button !== 0 || dragRef.current) return;
    const index = pointAt(e);
    if (index === null) return;
    const { pointerId, clientX: fromX, clientY: fromY } = e;
    const from = props.onDragStart(index);
    const px = {
      x: 1 / rootZoom() / box.clientWidth,
      y: 1 / rootZoom() / box.clientHeight,
    };
    // Above and below, the graph ends, unless it was typed further out.
    const limit = Math.max(range, Math.abs(from.gain));
    let [x, y] = [fromX, fromY];
    let frame: number | null = null;

    /** False if the point stays where it is. */
    const follow = () => {
      const old = drag.place ?? from;
      const sideways = x - fromX;
      const isSideways =
        old.freq !== from.freq ||
        Math.abs(sideways) >= SIDEWAYS_PX * rootZoom();
      const start = Math.max(LOWEST, Math.min(HIGHEST, from.freq));
      const freq = start * (HIGHEST / LOWEST) ** (sideways * px.x);
      const gain = from.gain + (fromY - y) * px.y * 2 * range;
      const next = {
        freq: isSideways
          ? fit(
              "freq",
              Number(Math.max(LOWEST, Math.min(HIGHEST, freq)).toPrecision(3)),
            )
          : from.freq,
        gain:
          y === fromY
            ? from.gain
            : fit("gain", Math.max(-limit, Math.min(limit, gain))),
      };
      if (next.freq === old.freq && next.gain === old.gain) return false;
      drag.place = next;
      return true;
    };
    const nextFrame = () => {
      frame = null;
      if (!follow()) return;
      draw();
      latest.current.onDrag(index, drag.place!);
    };
    const listeners = new AbortController();
    const offEscape = registerDismissable(DISMISS_PRIORITY.equalizer, () =>
      drag.end("cancel"),
    );
    const drag: Drag = {
      index,
      place: null,
      end(how) {
        if (dragRef.current !== drag) return;
        if (frame !== null) cancelAnimationFrame(frame);
        listeners.abort();
        offEscape();
        const { onDrag, onDragEnd } = latest.current;
        if (how === "commit" && follow()) onDrag(index, drag.place!);
        if (how === "cancel" && drag.place) onDrag(index, from);
        dragRef.current = null;
        setIsDragging(false);
        onDragEnd();
        draw();
      },
    };
    dragRef.current = drag;
    setIsDragging(true);

    const { signal } = listeners;
    const onMove = (ev: PointerEvent) => {
      if (ev.pointerId !== pointerId) return;
      // The release was missed, or another button is still down.
      if (!(ev.buttons & 1)) return drag.end("commit");
      [x, y] = [ev.clientX, ev.clientY];
      frame ??= requestAnimationFrame(nextFrame);
    };
    const onUp = (ev: PointerEvent) => {
      if (ev.pointerId !== pointerId) return;
      [x, y] = [ev.clientX, ev.clientY];
      drag.end("commit");
    };
    const stop = () => drag.end("commit");
    window.addEventListener("pointermove", onMove, { signal });
    window.addEventListener("pointerup", onUp, { signal });
    window.addEventListener("pointercancel", stop, { signal });
    window.addEventListener("blur", stop, { signal });
  };

  const lines = [-0.5, 0.5].map((part) => part * range);
  return (
    <div
      ref={boxRef}
      role="img"
      aria-label={t("equalizer.editor.graph")}
      onPointerDown={startDrag}
      onPointerMove={(e) => {
        if (!dragRef.current && !disabled) onPoint(pointAt(e));
      }}
      onPointerLeave={() => {
        if (!dragRef.current) onPoint(null);
      }}
      className={`relative w-full h-full touch-none rounded-lg bg-th-hl-faint ${
        isDragging
          ? "cursor-grabbing"
          : marked !== null && !disabled
            ? "cursor-grab"
            : ""
      }`}
    >
      <div
        data-scale
        className="absolute inset-0 text-[11px] leading-4 text-th-text-muted"
      >
        {LINES_HZ.map((freq) => (
          <div
            key={freq}
            className="absolute inset-y-0 w-px bg-th-border-subtle"
            style={{ left: `${freqToX(freq, 100)}%` }}
          >
            <span
              className={`absolute bottom-0.5 whitespace-nowrap ${freq === 10000 ? "right-1" : "left-1"}`}
            >
              {NAMES[freq]}
            </span>
          </div>
        ))}
        {lines.map((db) => (
          <div
            key={db}
            className="absolute inset-x-0 h-px bg-th-border-subtle"
            style={{ top: `${dbToY(db, 100, range)}%` }}
          >
            <span className="absolute bottom-0 right-1 whitespace-nowrap">
              {`${db > 0 ? "+" : ""}${db} dB`}
            </span>
          </div>
        ))}
        <div className="absolute inset-x-0 top-1/2 h-px bg-th-slider-track" />
      </div>
      <svg
        aria-hidden="true"
        className="absolute inset-0 w-full h-full"
        fill="none"
        strokeLinejoin="round"
      >
        <path ref={areaRef} className="fill-th-text-muted" fillOpacity="0.12" />
        <path
          ref={markedRef}
          data-line="marked"
          className="stroke-th-accent"
          strokeOpacity="0.7"
          style={{ strokeWidth: "var(--icon-stroke-2)" }}
        />
        <path
          ref={lineRef}
          data-line="correction"
          className="stroke-th-text-muted"
          style={{ strokeWidth: "var(--icon-stroke-3)" }}
        />
      </svg>
      {bands.map((_, i) => (
        <div
          key={i}
          ref={(el) => {
            pointRefs.current[i] = el;
          }}
          data-point={i}
          data-marked={marked === i ? "" : undefined}
          className="absolute w-3 h-3 -ml-1.5 -mt-1.5 rounded-full border-2 border-th-accent bg-th-surface pointer-events-none data-marked:z-10 data-marked:w-4 data-marked:h-4 data-marked:-ml-2 data-marked:-mt-2 data-marked:bg-th-accent"
        />
      ))}
    </div>
  );
});
