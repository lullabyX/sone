import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type PointerEvent as ReactPointerEvent,
  type RefObject,
} from "react";
import { useStore } from "jotai";
import i18n from "../i18n";
import { getTrackDisplayTitle, type Track } from "../types";
import type { PlaylistReorder } from "./usePlaylistReorder";
import type { TrackSelectionActions } from "../contexts/TrackSelectionContext";
import { rowDragActiveAtom } from "../atoms/ui";
import { useToast } from "../contexts/ToastContext";
import { usePageScrollElement } from "../contexts/PageScrollContext";
import { useEscapeDismiss } from "./useEscapeDismiss";
import { DISMISS_PRIORITY } from "../lib/dismissStack";

const THRESHOLD = 5;
const EDGE = 64;
const MAX_SPEED = 24;

export function pageZoom(): number {
  return parseFloat(document.documentElement.style.zoom || "1") || 1;
}

/** Pointer coordinates are visual pixels; fixed positions are layout pixels. */
export function dragCardTransform(x: number, y: number): string {
  const zoom = pageZoom();
  return `translate3d(${x / zoom + 14}px,${y / zoom + 10}px,0)`;
}

interface RowBox {
  key: string;
  top: number;
  height: number;
}

/** Where a drop at `y` lands among `rows` (in list order). */
export function dropTarget(
  rows: RowBox[],
  y: number,
  dragged: Set<string>,
): { before: string | null; lineY: number } | null {
  if (rows.length === 0) return null;
  let at = rows.findIndex((r) => r.top + r.height / 2 > y);
  if (at < 0) at = rows.length;
  let t = at;
  while (t < rows.length && dragged.has(rows[t].key)) t++;
  const mine = rows.flatMap((r, i) => (dragged.has(r.key) ? [i] : []));
  if (
    mine.length === dragged.size &&
    mine.every((i, k) => i === t - mine.length + k)
  ) {
    return null;
  }
  const last = rows[rows.length - 1];
  return {
    before: t < rows.length ? rows[t].key : null,
    lineY: at < rows.length ? rows[at].top : last.top + last.height,
  };
}

/** Pixels per frame to scroll with the pointer at `y`. */
export function autoScrollSpeed(
  y: number,
  top: number,
  bottom: number,
): number {
  const ramp = (depth: number) =>
    Math.ceil(MAX_SPEED * Math.min(1, depth / EDGE));
  if (y < top + EDGE) return -ramp(top + EDGE - y);
  if (y > bottom - EDGE) return ramp(y - (bottom - EDGE));
  return 0;
}

interface DragView {
  x: number;
  y: number;
  count: number;
  title: string;
}

interface Args {
  reorder: PlaylistReorder | undefined;
  sel: TrackSelectionActions | null;
  keys: string[];
  tracks: Track[];
  hasMore: boolean;
  /** Holds the list's rows; the insertion line is positioned inside it. */
  listRef: RefObject<HTMLElement | null>;
}

const IGNORE = "button, a, input, [data-row-link]";

/** Swallows the click a finished drag's release makes. */
function swallowNextClick() {
  const stop = (e: MouseEvent) => {
    e.stopPropagation();
    e.preventDefault();
    done();
  };
  const done = () => {
    window.removeEventListener("click", stop, true);
    clearTimeout(timer);
  };
  window.addEventListener("click", stop, true);
  const timer = setTimeout(done, 0);
}

/** Dragging rows of an own playlist to a new place. */
export function useRowDrag({
  reorder,
  sel,
  keys,
  tracks,
  hasMore,
  listRef,
}: Args) {
  const store = useStore();
  const { showToast } = useToast();
  const scrollEl = usePageScrollElement();
  const [drag, setDrag] = useState<DragView | null>(null);
  const cardRef = useRef<HTMLDivElement | null>(null);
  const lineRef = useRef<HTMLDivElement | null>(null);
  const cancelRef = useRef<() => void>(() => {});
  const abortRef = useRef<() => void>(() => {});
  const latest = useRef({
    reorder,
    sel,
    keys,
    tracks,
    hasMore,
    scrollEl,
    showToast,
  });
  useLayoutEffect(() => {
    latest.current = {
      reorder,
      sel,
      keys,
      tracks,
      hasMore,
      scrollEl,
      showToast,
    };
  });

  useEffect(() => () => abortRef.current(), []);

  useEscapeDismiss(
    drag !== null,
    () => cancelRef.current(),
    DISMISS_PRIORITY.rowDrag,
  );

  const onPointerDown = useCallback(
    (e: ReactPointerEvent<HTMLElement>, key: string, track: Track) => {
      if (e.button !== 0 || e.ctrlKey || e.shiftKey || e.altKey || e.metaKey) {
        return;
      }
      const hit = (e.target as Element).closest?.(IGNORE);
      if (hit && e.currentTarget.contains(hit)) return;

      // A press whose release never arrived.
      abortRef.current();
      const { pointerId } = e;
      const x0 = e.clientX;
      const y0 = e.clientY;
      let x = x0;
      let y = y0;
      let phase: "pending" | "dragging" | "inert" = "pending";
      let moving: Track[] = [];
      let movingKeys = new Set<string>();
      /** Entry key to drop before; null = the end; undefined = no drop. */
      let before: string | null | undefined;
      let raf = 0;
      let lastScroll = NaN;

      const place = () => {
        const card = cardRef.current;
        if (card) card.style.transform = dragCardTransform(x, y);
        const list = listRef.current;
        const line = lineRef.current;
        if (!list) return;
        const rows = [...list.querySelectorAll<HTMLElement>("[data-row-key]")]
          .map((el) => {
            const r = el.getBoundingClientRect();
            return { key: el.dataset.rowKey!, top: r.top, height: r.height };
          })
          .sort((a, b) => a.top - b.top);
        let hit = dropTarget(rows, y, movingKeys);
        if (hit && hit.before === null) {
          // Past the last mounted row: the next loaded row, or the end once
          // every row is loaded.
          const { keys: all, hasMore: more } = latest.current;
          const next = all.indexOf(rows[rows.length - 1].key) + 1;
          if (next > 0 && next < all.length)
            hit = { ...hit, before: all[next] };
          else if (more) hit = null;
        }
        before = hit?.before;
        if (!line) return;
        if (!hit) {
          line.style.display = "none";
          return;
        }
        const top = (hit.lineY - list.getBoundingClientRect().top) / pageZoom();
        line.style.display = "block";
        line.style.transform = `translateY(${top - 1}px)`;
      };

      const tick = () => {
        raf = requestAnimationFrame(tick);
        const s = latest.current.scrollEl;
        if (!s) return;
        const r = s.getBoundingClientRect();
        const v = autoScrollSpeed(y, r.top, r.bottom);
        if (v !== 0) s.scrollTop += v;
        if (s.scrollTop !== lastScroll) {
          lastScroll = s.scrollTop;
          place();
        }
      };

      const stopVisuals = () => {
        if (phase !== "dragging") return;
        phase = "inert";
        cancelAnimationFrame(raf);
        document.documentElement.classList.remove("select-none");
        if (lineRef.current) lineRef.current.style.display = "none";
        store.set(rowDragActiveAtom, false);
        setDrag(null);
      };

      const begin = () => {
        const { reorder: r, sel: s } = latest.current;
        if (!r?.enabled) {
          phase = "inert";
          latest.current.showToast(
            r?.sortLabel
              ? i18n.t("menus:reorder.sortedSwitch", { sort: r.sortLabel })
              : (r?.blockedReason ?? i18n.t("menus:reorder.onlyCustomOrder")),
            "info",
          );
          return;
        }
        const selection = s ? store.get(s.selectionAtom) : null;
        if (s && selection?.byKey.has(key)) {
          moving = s.selectedTracks();
          movingKeys = new Set(selection.order);
        } else {
          moving = [track];
          movingKeys = new Set([key]);
        }
        phase = "dragging";
        try {
          listRef.current?.setPointerCapture?.(pointerId);
        } catch {
          // The pointer is already up.
        }
        window.getSelection()?.removeAllRanges();
        document.documentElement.classList.add("select-none");
        store.set(rowDragActiveAtom, true);
        setDrag({
          x,
          y,
          count: moving.length,
          title: getTrackDisplayTitle(moving[0]),
        });
        place();
        raf = requestAnimationFrame(tick);
      };

      const onMove = (ev: PointerEvent) => {
        if (ev.pointerId !== pointerId) return;
        x = ev.clientX;
        y = ev.clientY;
        if (phase === "pending" && Math.hypot(x - x0, y - y0) >= THRESHOLD) {
          begin();
        } else if (phase === "dragging") {
          place();
        }
      };

      const end = () => {
        window.removeEventListener("pointermove", onMove);
        window.removeEventListener("pointerup", onUp);
        window.removeEventListener("pointercancel", onCancel);
        window.removeEventListener("dragstart", noNativeDrag);
        window.removeEventListener("blur", abort);
        list?.removeEventListener("lostpointercapture", onLostCapture);
        cancelRef.current = () => {};
        abortRef.current = () => {};
      };

      const onUp = (ev: PointerEvent) => {
        if (ev.pointerId !== pointerId) return;
        const wasPending = phase === "pending";
        if (phase === "dragging") {
          x = ev.clientX;
          y = ev.clientY;
          place();
          const target = before;
          stopVisuals();
          if (target !== undefined) {
            const { keys: all, tracks: rows, reorder: r } = latest.current;
            const at = target === null ? -1 : all.indexOf(target);
            if (target === null || at >= 0) {
              void r?.moveBefore(moving, target === null ? null : rows[at]);
            }
          }
        }
        end();
        if (!wasPending) swallowNextClick();
      };

      const onCancel = (ev: PointerEvent) => {
        if (ev.pointerId !== pointerId) return;
        stopVisuals();
        end();
      };

      const noNativeDrag = (ev: DragEvent) => ev.preventDefault();

      // The release can go missing (Alt+Tab mid-drag): don't wait for it.
      const abort = () => {
        stopVisuals();
        end();
      };
      const onLostCapture = (ev: PointerEvent) => {
        if (ev.pointerId === pointerId) abort();
      };
      const list = listRef.current;

      cancelRef.current = stopVisuals;
      abortRef.current = abort;
      window.addEventListener("pointermove", onMove);
      window.addEventListener("pointerup", onUp);
      window.addEventListener("pointercancel", onCancel);
      window.addEventListener("dragstart", noNativeDrag);
      window.addEventListener("blur", abort);
      list?.addEventListener("lostpointercapture", onLostCapture);
    },
    [store, listRef],
  );

  return {
    onRowPointerDown: reorder ? onPointerDown : undefined,
    drag,
    cardRef,
    lineRef,
  };
}
