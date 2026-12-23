import type { RefCallback } from "react";

/**
 * Column counts for the card rows and media grids, picked from the measured
 * width. Container queries can't do it: under the UI zoom WebKitGTK 2.54
 * measures the container unzoomed where 2.52 measured it zoomed, so the same
 * window got different columns. The steps reproduce the 2.52 layout.
 */

type Steps = readonly (readonly [minWidth: number, columns: number])[];

export function columnsAt(width: number, base: number, steps: Steps): number {
  let cols = base;
  for (const [min, n] of steps) if (width >= min) cols = n;
  return cols;
}

// On-screen px (layout width × zoom): the zoom gives bigger cards, not fewer.
const CARD_STEPS: Steps = [
  [802, 3],
  [1016, 4],
  [1230, 5],
  [1444, 6],
  [1658, 7],
  [1824, 8],
];
const VIDEO_STEPS: Steps = [
  [900, 3],
  [1200, 4],
  [1500, 5],
  [1800, 6],
];
const PROMO_STEPS: Steps = [
  [800, 2],
  [1400, 3],
  [2000, 4],
];
// rem, against the layout width: Tailwind's @sm @lg @3xl @5xl @7xl.
const MEDIA_GRID_REM_STEPS: Steps = [
  [24, 2],
  [32, 3],
  [48, 4],
  [64, 5],
  [80, 6],
];

/**
 * Layout runs in 1/64 px, and a measured width can come out short of the one
 * the engine compared: by 1/64 on screen, and by 1/64 again in ResizeObserver.
 */
function slack(zoom: number): number {
  return (1 + 1 / zoom) / 64;
}

export function cardScrollColumns(layoutWidth: number, zoom: number) {
  const w = (layoutWidth + slack(zoom)) * zoom;
  return {
    card: columnsAt(w, 2, CARD_STEPS),
    video: columnsAt(w, 2, VIDEO_STEPS),
    promo: columnsAt(w, 1, PROMO_STEPS),
  };
}

export function mediaGridColumns(
  layoutWidth: number,
  zoom: number,
  remPx = 16,
): number {
  return columnsAt(
    (layoutWidth + slack(zoom)) / remPx,
    1,
    MEDIA_GRID_REM_STEPS,
  );
}

function observeWidth(
  apply: (el: HTMLElement, width: number) => void,
): RefCallback<HTMLElement> {
  return (el) => {
    if (!el || typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver((entries) => {
      const width = entries[entries.length - 1].contentRect.width;
      // A hidden tab reports zero: keep the last count.
      if (width > 0) apply(el, width);
    });
    ro.observe(el);
    return () => ro.disconnect();
  };
}

function rootZoom(): number {
  return parseFloat(document.documentElement.style.zoom || "1") || 1;
}

function rootRemPx(): number {
  return parseFloat(getComputedStyle(document.documentElement).fontSize) || 16;
}

/** For `.card-scroll`: sets the `--cols-*` its items read. */
export const cardScrollRef = observeWidth((el, width) => {
  const cols = cardScrollColumns(width, rootZoom());
  el.style.setProperty("--cols-card", String(cols.card));
  el.style.setProperty("--cols-video", String(cols.video));
  el.style.setProperty("--cols-promo", String(cols.promo));
});

/** For the player bar's right group: too narrow for the format beside the badge,
 *  and too narrow for the badge on one line. */
export const playerExtrasRef = observeWidth((el, width) => {
  el.toggleAttribute("data-narrow", width < 400);
  el.toggleAttribute("data-tight", width < 304);
});

/** For MediaGrid: sets `--media-grid-cols`. */
export const mediaGridRef = observeWidth((el, width) => {
  el.style.setProperty(
    "--media-grid-cols",
    String(mediaGridColumns(width, rootZoom(), rootRemPx())),
  );
});
