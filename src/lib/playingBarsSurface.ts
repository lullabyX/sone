import { invoke } from "@tauri-apps/api/core";

/**
 * Draws the bouncing bars of the playing row on a surface of their own while
 * the page is still (#352).
 *
 * The bars are the one thing in the app that changes 60 times a second with
 * nothing else going on, and WebKitGTK on GTK 3 presents the whole window again
 * for every frame that changes, however small the change. A small surface laid
 * over the row is presented by itself, so the window is left alone.
 *
 * The surface floats above the page, so it is only used while the bars sit
 * still and uncovered; anything that could move or cover them puts them back
 * in the page first. Both draw the same bounce in step, so the swap is not
 * seen.
 */

/** How long the page must have been still before the surface takes over. */
export const SETTLE_MS = 500;
/** How often the surface's place is checked against the page. */
export const RECHECK_MS = 100;

const ISOLATED_ATTR = "data-bars-isolated";

/** Window pixels, which under the UI zoom is what rects and pointers report. */
export interface BarsPlacement {
  x: number;
  y: number;
  width: number;
  height: number;
  barWidth: number;
  /** Red, green, blue 0–255 and alpha 0–1. */
  color: [number, number, number, number];
  /** Where the first bar's bounce was at `atEpochMs`. */
  phaseMs: number;
  atEpochMs: number;
}

export interface BarsBackend {
  supported(): Promise<boolean>;
  show(placement: BarsPlacement): Promise<void>;
  hide(): Promise<void>;
}

function parseColor(css: string): BarsPlacement["color"] | null {
  const m =
    /^rgba?\(\s*(\d+)[,\s]+(\d+)[,\s]+(\d+)(?:\s*[,/]\s*([\d.]+))?\s*\)$/.exec(
      css,
    );
  if (!m) return null;
  const alpha = m[4] === undefined ? 1 : +m[4];
  // Nothing to draw: also what an unset or unknown colour computes to.
  if (alpha === 0) return null;
  return [+m[1], +m[2], +m[3], alpha];
}

function bars(el: HTMLElement): HTMLElement[] {
  return Array.from(el.querySelectorAll<HTMLElement>(".playing-bar"));
}

function bounce(bar: HTMLElement): Animation | undefined {
  return bar.getAnimations?.()[0];
}

/** Where the surface would go, or null while the bars must stay in the page. */
function measure(el: HTMLElement): BarsPlacement | null {
  if (document.visibilityState !== "visible") return null;
  const [bar] = bars(el);
  if (!bar) return null;
  const rect = el.getBoundingClientRect();
  if (!(rect.width > 0 && rect.height > 0)) return null;

  // Uncovered and unclipped: the bars are what a click would land on, at the
  // middle and just inside each corner.
  const points = [
    [rect.left + rect.width / 2, rect.top + rect.height / 2],
    [rect.left + 1, rect.top + 1],
    [rect.left + rect.width - 1, rect.top + 1],
    [rect.left + 1, rect.top + rect.height - 1],
    [rect.left + rect.width - 1, rect.top + rect.height - 1],
  ];
  for (const [x, y] of points) {
    const hit = document.elementFromPoint(x, y);
    if (!hit || !el.contains(hit)) return null;
  }

  // The surface is always opaque, so a fading ancestor keeps the bars.
  for (let a: HTMLElement | null = el; a; a = a.parentElement) {
    if (parseFloat(getComputedStyle(a).opacity) < 1) return null;
  }

  const color = parseColor(getComputedStyle(bar).backgroundColor);
  const phaseMs = bounce(bar)?.currentTime;
  if (!color || typeof phaseMs !== "number") return null;

  return {
    x: rect.left,
    y: rect.top,
    width: rect.width,
    height: rect.height,
    barWidth: bar.getBoundingClientRect().width,
    color,
    phaseMs,
    atEpochMs: Date.now(),
  };
}

function samePlace(a: BarsPlacement, b: BarsPlacement): boolean {
  const near = (p: number, q: number) => Math.abs(p - q) < 0.01;
  return (
    near(a.x, b.x) &&
    near(a.y, b.y) &&
    near(a.width, b.width) &&
    near(a.height, b.height) &&
    near(a.barWidth, b.barWidth) &&
    a.color.every((c, i) => c === b.color[i])
  );
}

export function createPlayingBarsSurface(backend: BarsBackend) {
  const elements = new Set<HTMLElement>();
  let supported: Promise<boolean> | null = null;
  let isolated: { el: HTMLElement; placement: BarsPlacement } | null = null;
  let settleTimer: ReturnType<typeof setTimeout> | null = null;
  let recheckTimer: ReturnType<typeof setInterval> | null = null;
  let observer: MutationObserver | null = null;
  // Bumped whenever the bars go back to the page, so a surface that finishes
  // showing afterwards is hidden again.
  let generation = 0;

  function scheduleSettle() {
    if (settleTimer !== null) clearTimeout(settleTimer);
    settleTimer = setTimeout(settle, SETTLE_MS);
  }

  async function settle() {
    settleTimer = null;
    if (isolated || elements.size !== 1) return;
    const [el] = elements;
    const gen = generation;
    supported ??= backend.supported().catch(() => false);
    if (!(await supported)) return;
    if (gen !== generation) return;

    const placement = measure(el);
    if (!placement) {
      // Covered, clipped or hidden for now: look again later.
      scheduleSettle();
      return;
    }
    try {
      await backend.show(placement);
    } catch {
      supported = Promise.resolve(false);
      return;
    }
    if (gen !== generation || !elements.has(el)) {
      void backend.hide().catch(() => {});
      return;
    }
    isolated = { el, placement };
    el.setAttribute(ISOLATED_ATTR, "");
    recheckTimer = setInterval(recheck, RECHECK_MS);
    observer = new MutationObserver(recheck);
    observer.observe(document.body, {
      childList: true,
      attributes: true,
      subtree: true,
    });
  }

  function takeBack() {
    generation++;
    if (!isolated) return;
    const { el, placement } = isolated;
    isolated = null;
    if (recheckTimer !== null) clearInterval(recheckTimer);
    recheckTimer = null;
    observer?.disconnect();
    observer = null;
    // The page's bars were paused; put them where the surface's bars are now.
    const phaseMs = placement.phaseMs + (Date.now() - placement.atEpochMs);
    for (const bar of bars(el)) {
      const animation = bounce(bar);
      if (animation) animation.currentTime = phaseMs;
    }
    el.removeAttribute(ISOLATED_ATTR);
    void backend.hide().catch(() => {});
  }

  function disturb() {
    takeBack();
    scheduleSettle();
  }

  function recheck() {
    if (!isolated) return;
    const now = measure(isolated.el);
    if (!now || !samePlace(now, isolated.placement)) disturb();
  }

  function onScroll(e: Event) {
    const target = e.target;
    if (!(target instanceof Node)) return;
    for (const el of elements) {
      if (target.contains(el)) {
        disturb();
        return;
      }
    }
  }

  function listen(on: boolean) {
    const change = on ? "addEventListener" : "removeEventListener";
    document[change]("scroll", onScroll, true);
    document[change]("visibilitychange", disturb);
    window[change]("resize", disturb);
    window[change]("pointerdown", disturb, true);
  }

  return {
    register(el: HTMLElement): () => void {
      if (elements.size === 0) listen(true);
      elements.add(el);
      disturb();
      return () => {
        elements.delete(el);
        if (isolated?.el === el) takeBack();
        else generation++;
        if (settleTimer !== null) clearTimeout(settleTimer);
        settleTimer = null;
        if (elements.size === 0) listen(false);
        else scheduleSettle();
      };
    },
  };
}

const tauriBackend: BarsBackend = {
  supported: () => invoke<boolean>("playing_bars_supported"),
  show: (placement) => invoke("playing_bars_show", { placement }),
  hide: () => invoke("playing_bars_hide"),
};

let shared: ReturnType<typeof createPlayingBarsSurface> | null = null;

/** Registers the bars of a playing row; returns the function that removes them. */
export function registerPlayingBars(el: HTMLElement): () => void {
  shared ??= createPlayingBarsSurface(tauriBackend);
  return shared.register(el);
}
