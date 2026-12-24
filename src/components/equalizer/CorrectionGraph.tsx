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

interface CorrectionGraphProps {
  bands: Band[];
  marked: number | null;
  disabled: boolean;
  /** The pointer is near this point, or near none. */
  onPoint: (index: number | null) => void;
  onDragStart: (index: number) => void;
  /** A step of a drag. It shows by itself, so `bands` can wait for the end. */
  onDrag: (bands: Band[], index: number) => void;
  /** After a drag, or null if nothing was moved. */
  onDragEnd: (bands: Band[] | null, index: number) => void;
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

interface Drag {
  index: number;
  bands: Band[];
  end: (how: "commit" | "cancel") => void;
}

/** The sum of the adjustments in grey, with a point for each. What moves is
 *  drawn by hand, once per frame, so a drag needs no render. */
export default memo(function CorrectionGraph(props: CorrectionGraphProps) {
  const { bands, marked, disabled, onPoint } = props;
  const { t } = useTranslation("player");
  const [range, setRange] = useState(() => rangeFor(bands));
  const fitting = rangeFor(bands, range);
  if (fitting !== range) setRange(fitting);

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
    const bands = dragRef.current?.bands ?? latest.current.bands;
    const marked = dragRef.current?.index ?? latest.current.marked;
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
      point.style.top = `${dbToY(band.gain, 100, range)}%`;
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
    if (disabled) dragRef.current?.end("commit");
  }, [disabled]);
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
        y - dbToY(band.gain, box.clientHeight, range),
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
    const before = bands;
    const from = bands[index];
    const px = {
      x: 1 / rootZoom() / box.clientWidth,
      y: 1 / rootZoom() / box.clientHeight,
    };
    let [x, y] = [fromX, fromY];
    let frame: number | null = null;

    /** False if the point stays where it is. */
    const follow = () => {
      const old = drag.bands[index];
      const sideways = x - fromX;
      const isSideways =
        old.freq !== from.freq ||
        Math.abs(sideways) >= SIDEWAYS_PX * rootZoom();
      const start = Math.max(LOWEST, Math.min(HIGHEST, from.freq));
      const freq = start * (HIGHEST / LOWEST) ** (sideways * px.x);
      const gain = from.gain + (fromY - y) * px.y * 2 * range;
      const next = {
        ...from,
        freq: isSideways
          ? fit(
              "freq",
              Number(Math.max(LOWEST, Math.min(HIGHEST, freq)).toPrecision(3)),
            )
          : from.freq,
        // Above and below, the graph ends.
        gain:
          y === fromY
            ? from.gain
            : fit("gain", Math.max(-range, Math.min(range, gain))),
      };
      if (next.freq === old.freq && next.gain === old.gain) return false;
      drag.bands = before.map((b, i) => (i === index ? next : b));
      return true;
    };
    const nextFrame = () => {
      frame = null;
      if (!follow()) return;
      draw();
      latest.current.onDrag(drag.bands, index);
    };
    const listeners = new AbortController();
    const offEscape = registerDismissable(DISMISS_PRIORITY.equalizer, () =>
      drag.end("cancel"),
    );
    const drag: Drag = {
      index,
      bands: before,
      end(how) {
        if (dragRef.current !== drag) return;
        if (frame !== null) cancelAnimationFrame(frame);
        listeners.abort();
        offEscape();
        if (how === "commit") follow();
        const hasMoved = drag.bands !== before;
        dragRef.current = null;
        boxRef.current?.removeAttribute("data-dragging");
        latest.current.onDragEnd(
          !hasMoved ? null : how === "cancel" ? before : drag.bands,
          index,
        );
        draw();
      },
    };
    dragRef.current = drag;
    box.setAttribute("data-dragging", "");
    props.onDragStart(index);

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
      className={`relative w-full h-full touch-none rounded-lg bg-th-hl-faint data-dragging:cursor-grabbing ${
        marked !== null && !disabled ? "cursor-grab" : ""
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
