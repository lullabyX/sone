import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render } from "@testing-library/react";

import TiltCover from "./TiltCover";

// Records what a real WebGL2 context would show: the last uploaded image, and
// which one each draw call paints.
let uploaded = "";
let drawn: string[] = [];
let webgl = true;
const gl = new Proxy({} as Record<string, unknown>, {
  get: (_, name) => {
    if (name === "getExtension") return () => null;
    if (name === "texImage2D")
      return (...args: unknown[]) => {
        uploaded = (args[5] as HTMLImageElement).src;
      };
    if (name === "drawArrays") return () => drawn.push(uploaded);
    return () => 1;
  },
});

const incomplete = new Set<string>();
let frames = new Map<number, FrameRequestCallback>();
let clock = 0;

beforeEach(() => {
  uploaded = "";
  drawn = [];
  webgl = true;
  incomplete.clear();
  frames = new Map();
  let id = 0;
  vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
    frames.set(++id, cb);
    return id;
  });
  vi.stubGlobal("cancelAnimationFrame", (n: number) => frames.delete(n));
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation((() =>
    webgl ? gl : null) as never);
  vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(200);
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({
    left: 0,
    top: 0,
    width: 200,
    height: 200,
  } as DOMRect);
  vi.spyOn(HTMLImageElement.prototype, "complete", "get").mockImplementation(
    function (this: HTMLImageElement) {
      return !incomplete.has(this.src);
    },
  );
  vi.spyOn(HTMLImageElement.prototype, "naturalWidth", "get").mockReturnValue(
    640,
  );
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

const A = "http://covers/a";
const B = "http://covers/b";
const cover = (src?: string) => (
  <TiltCover>{src ? <img src={src} /> : <p>placeholder</p>}</TiltCover>
);

function setup(src?: string) {
  const { container, rerender } = render(cover(src));
  const outer = container.firstElementChild as HTMLElement;
  const root = outer.firstElementChild as HTMLElement;
  const canvas = container.querySelector("canvas")!;
  /** Lets observers run, then every frame until the tilt has settled. */
  const settle = async () => {
    await act(async () => {});
    for (let i = 0; frames.size > 0 && i < 500; i++) {
      const due = [...frames.values()];
      frames.clear();
      clock += 16;
      for (const frame of due) frame(clock);
    }
    expect(frames.size).toBe(0);
  };
  return {
    root,
    /** What is seen: the tilted copy's image, or the page's own content. */
    seen: () => {
      const copy = canvas.style.opacity === "1";
      expect(root.style.visibility).toBe(copy ? "hidden" : "");
      return copy ? drawn[drawn.length - 1] : "page";
    },
    hover: async () => {
      fireEvent.mouseMove(outer, { clientX: 60, clientY: 60 });
      await settle();
    },
    leave: async () => {
      fireEvent.mouseLeave(outer);
      await settle();
    },
    show: async (next?: string) => {
      rerender(cover(next));
      await settle();
    },
    loaded: async () => {
      incomplete.clear();
      fireEvent.load(container.querySelector("img")!);
      await settle();
    },
  };
}

it("shows the placeholder, not the previous cover, on the next hover", async () => {
  const { seen, hover, leave, show } = setup(A);
  await hover();
  expect(seen()).toBe(A);
  await leave();
  await show();
  drawn = [];
  await hover();
  expect(seen()).toBe("page");
  expect(drawn).toEqual([]);

  await leave();
  await show(B);
  await hover();
  expect(seen()).toBe(B);
});

it("follows the song while the mouse rests on the cover", async () => {
  const { root, seen, hover, leave, show, loaded } = setup(A);
  await hover();
  await show();
  expect(seen()).toBe("page");

  incomplete.add(B);
  await show(B);
  expect(seen()).toBe("page");
  await loaded();
  expect(seen()).toBe(B);

  await leave();
  expect(seen()).toBe("page");
  expect(root.style.transform).toBe("");
});

it("does not show the cover before last while a new one loads", async () => {
  const { seen, hover, leave, show } = setup(A);
  await hover();
  await leave();
  await show();
  incomplete.add(B);
  await show(B);
  await hover();
  expect(seen()).toBe("page");
});

it("takes over a cover that changes under a resting mouse", async () => {
  const { seen, hover, show, loaded } = setup(A);
  await hover();
  incomplete.add(B);
  await show(B);
  // Both songs have a cover: no gap between them.
  expect(seen()).toBe(A);
  await loaded();
  expect(seen()).toBe(B);
});

it("leaves the copy hidden when a cover loads without a hover", async () => {
  const { seen, loaded } = setup(A);
  await loaded();
  expect(seen()).toBe("page");
  expect(drawn).toEqual([]);
});

it("always shows the page's own content without WebGL2", async () => {
  webgl = false;
  const { root, seen, hover, leave, show } = setup(A);
  await hover();
  expect(seen()).toBe("page");
  expect(root.style.transform).toContain("rotateX");
  await show();
  await hover();
  expect(seen()).toBe("page");
  await leave();
  expect(root.style.transform).toBe("");
});
