import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import {
  createPlayingBarsSurface,
  SETTLE_MS,
  RECHECK_MS,
  type BarsBackend,
  type BarsPlacement,
} from "./playingBarsSurface";

const RECT = { left: 350.5, top: 560, width: 15, height: 16 };

function makeBackend(supported = true) {
  const shown: BarsPlacement[] = [];
  const backend: BarsBackend & { hides: number } = {
    hides: 0,
    supported: vi.fn(async () => supported),
    show: vi.fn(async (p: BarsPlacement) => {
      shown.push(p);
    }),
    hide: vi.fn(async () => {
      backend.hides++;
    }),
  };
  return { backend, shown };
}

interface FakeAnimation {
  currentTime: number;
}

/** The bars as TrackList renders them, laid out at `rect` inside a scroller. */
function mountBars(rect = RECT) {
  const scroller = document.createElement("div");
  const el = document.createElement("div");
  const animations: FakeAnimation[] = [];
  for (let i = 0; i < 3; i++) {
    const bar = document.createElement("span");
    bar.className = "playing-bar";
    bar.style.backgroundColor = "rgb(0, 255, 255)";
    bar.getBoundingClientRect = () =>
      ({ ...rect, left: rect.left + i * 6, width: 3 }) as DOMRect;
    const animation = { currentTime: 1234 };
    animations.push(animation);
    Object.assign(bar, { getAnimations: () => [animation] });
    el.appendChild(bar);
  }
  const box = { ...rect };
  el.getBoundingClientRect = () => ({ ...box }) as DOMRect;
  scroller.appendChild(el);
  document.body.appendChild(scroller);
  return { el, scroller, animations, box };
}

/** Lets the fake timers run and the awaited backend calls settle. */
async function advance(ms: number) {
  await vi.advanceTimersByTimeAsync(ms);
}

let topmost: Element | null = null;

beforeEach(() => {
  vi.useFakeTimers();
  topmost = null;
  // jsdom has no layout: the element on top is whatever the test says, and by
  // default the bars themselves.
  Object.assign(document, {
    elementFromPoint: () =>
      topmost ?? document.querySelector(".playing-bar")?.parentElement,
  });
});

afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
  document.body.innerHTML = "";
});

describe("playing bars surface", () => {
  it("hands the bars to the surface once the page has been still", async () => {
    const { backend, shown } = makeBackend();
    const { el } = mountBars();
    vi.setSystemTime(10_000);
    createPlayingBarsSurface(backend).register(el);

    await advance(SETTLE_MS - 1);
    expect(shown).toHaveLength(0);
    expect(el.hasAttribute("data-bars-isolated")).toBe(false);

    await advance(1);
    expect(shown).toEqual([
      {
        x: 350.5,
        y: 560,
        width: 15,
        height: 16,
        barWidth: 3,
        color: [0, 255, 255, 1],
        phaseMs: 1234,
        atEpochMs: 10_000 + SETTLE_MS,
      },
    ]);
    expect(el.hasAttribute("data-bars-isolated")).toBe(true);
  });

  it("takes the bars back when their list scrolls, then hands them over again", async () => {
    const { backend, shown } = makeBackend();
    const { el, scroller } = mountBars();
    createPlayingBarsSurface(backend).register(el);
    await advance(SETTLE_MS);

    scroller.dispatchEvent(new Event("scroll"));
    await advance(0);
    expect(backend.hides).toBe(1);
    expect(el.hasAttribute("data-bars-isolated")).toBe(false);

    await advance(SETTLE_MS);
    expect(shown).toHaveLength(2);
    expect(el.hasAttribute("data-bars-isolated")).toBe(true);
  });

  it("keeps the surface when something else scrolls", async () => {
    const { backend } = makeBackend();
    const { el } = mountBars();
    const other = document.createElement("div");
    document.body.appendChild(other);
    createPlayingBarsSurface(backend).register(el);
    await advance(SETTLE_MS);

    other.dispatchEvent(new Event("scroll"));
    await advance(0);
    expect(backend.hides).toBe(0);
    expect(el.hasAttribute("data-bars-isolated")).toBe(true);
  });

  it.each(["resize", "pointerdown"])(
    "takes the bars back on %s",
    async (type) => {
      const { backend } = makeBackend();
      const { el } = mountBars();
      createPlayingBarsSurface(backend).register(el);
      await advance(SETTLE_MS);

      window.dispatchEvent(new Event(type));
      await advance(0);
      expect(backend.hides).toBe(1);
      expect(el.hasAttribute("data-bars-isolated")).toBe(false);
    },
  );

  it("leaves the bars in the page while something covers them", async () => {
    const { backend, shown } = makeBackend();
    const { el } = mountBars();
    topmost = document.createElement("div");
    createPlayingBarsSurface(backend).register(el);

    await advance(SETTLE_MS * 3);
    expect(shown).toHaveLength(0);
    expect(el.hasAttribute("data-bars-isolated")).toBe(false);
  });

  it("takes the bars back as soon as a new element covers them", async () => {
    const { backend } = makeBackend();
    const { el } = mountBars();
    createPlayingBarsSurface(backend).register(el);
    await advance(SETTLE_MS);

    topmost = document.createElement("div");
    document.body.appendChild(topmost);
    await advance(0);
    expect(backend.hides).toBe(1);
    expect(el.hasAttribute("data-bars-isolated")).toBe(false);
  });

  it("takes the bars back when they move without any event", async () => {
    const { backend } = makeBackend();
    const { el, box } = mountBars();
    createPlayingBarsSurface(backend).register(el);
    await advance(SETTLE_MS);

    box.top += 40;
    await advance(RECHECK_MS);
    expect(backend.hides).toBe(1);
    expect(el.hasAttribute("data-bars-isolated")).toBe(false);
  });

  it("takes the bars back when an ancestor fades", async () => {
    const { backend } = makeBackend();
    const { el, scroller } = mountBars();
    createPlayingBarsSurface(backend).register(el);
    await advance(SETTLE_MS);

    scroller.style.opacity = "0.4";
    await advance(RECHECK_MS);
    expect(backend.hides).toBe(1);
  });

  it("leaves the bars in the page while the window is hidden", async () => {
    const { backend, shown } = makeBackend();
    const { el } = mountBars();
    vi.spyOn(document, "visibilityState", "get").mockReturnValue("hidden");
    createPlayingBarsSurface(backend).register(el);

    await advance(SETTLE_MS * 2);
    expect(shown).toHaveLength(0);
  });

  it("takes the bars back when the window is hidden", async () => {
    const { backend } = makeBackend();
    const { el } = mountBars();
    createPlayingBarsSurface(backend).register(el);
    await advance(SETTLE_MS);

    vi.spyOn(document, "visibilityState", "get").mockReturnValue("hidden");
    document.dispatchEvent(new Event("visibilitychange"));
    await advance(0);
    expect(backend.hides).toBe(1);
  });

  it("never uses the surface where the backend has none", async () => {
    const { backend, shown } = makeBackend(false);
    const { el } = mountBars();
    createPlayingBarsSurface(backend).register(el);

    await advance(SETTLE_MS * 3);
    expect(shown).toHaveLength(0);
    expect(el.hasAttribute("data-bars-isolated")).toBe(false);
  });

  it("leaves two sets of bars in the page: there is one surface", async () => {
    const { backend, shown } = makeBackend();
    const a = mountBars();
    const b = mountBars({ ...RECT, top: 700 });
    const surface = createPlayingBarsSurface(backend);
    surface.register(a.el);
    surface.register(b.el);

    await advance(SETTLE_MS * 2);
    expect(shown).toHaveLength(0);
  });

  it("hides the surface when the bars unmount", async () => {
    const { backend } = makeBackend();
    const { el } = mountBars();
    const unregister = createPlayingBarsSurface(backend).register(el);
    await advance(SETTLE_MS);

    unregister();
    await advance(0);
    expect(backend.hides).toBe(1);
    expect(el.hasAttribute("data-bars-isolated")).toBe(false);
  });

  it("resumes the page's bars where the surface's bars are", async () => {
    const { backend } = makeBackend();
    const { el, animations } = mountBars();
    vi.setSystemTime(50_000);
    createPlayingBarsSurface(backend).register(el);
    await advance(SETTLE_MS);

    await advance(RECHECK_MS * 7);
    window.dispatchEvent(new Event("resize"));
    await advance(0);
    for (const animation of animations) {
      expect(animation.currentTime).toBe(1234 + RECHECK_MS * 7);
    }
  });

  it("leaves bars it cannot read the colour of in the page", async () => {
    const { backend, shown } = makeBackend();
    const { el } = mountBars();
    for (const bar of el.children) {
      (bar as HTMLElement).style.backgroundColor = "";
    }
    createPlayingBarsSurface(backend).register(el);

    await advance(SETTLE_MS * 2);
    expect(shown).toHaveLength(0);
  });

  it("hides a surface that was shown after the bars had gone", async () => {
    const { backend } = makeBackend();
    const { el } = mountBars();
    let finishShow = () => {};
    backend.show = vi.fn(
      () => new Promise<void>((resolve) => (finishShow = resolve)),
    );
    const unregister = createPlayingBarsSurface(backend).register(el);
    await advance(SETTLE_MS);

    unregister();
    finishShow();
    await advance(0);
    expect(backend.hides).toBe(1);
    expect(el.hasAttribute("data-bars-isolated")).toBe(false);
  });
});
