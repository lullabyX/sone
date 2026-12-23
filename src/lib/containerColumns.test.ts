import { describe, expect, it, vi } from "vitest";
import {
  cardScrollColumns,
  columnsAt,
  mediaGridColumns,
  playerExtrasRef,
} from "./containerColumns";

describe("columnsAt", () => {
  it("takes the last step reached, inclusive", () => {
    const steps = [
      [100, 2],
      [200, 3],
    ] as const;
    expect(columnsAt(99.9, 1, steps)).toBe(1);
    expect(columnsAt(100, 1, steps)).toBe(2);
    expect(columnsAt(199, 1, steps)).toBe(2);
    expect(columnsAt(200, 1, steps)).toBe(3);
  });
});

describe("cardScrollColumns", () => {
  it("switches on the on-screen width", () => {
    expect(cardScrollColumns(801.9, 1).card).toBe(2);
    expect(cardScrollColumns(802, 1).card).toBe(3);
    expect(cardScrollColumns(1824, 1).card).toBe(8);
    // Zoom 1.5: 536 layout px is 804 on screen.
    expect(cardScrollColumns(534, 1.5).card).toBe(2);
    expect(cardScrollColumns(536, 1.5).card).toBe(3);
    expect(cardScrollColumns(1216, 1.5).card).toBe(8);
    // 1000 at zoom 1.2 measures as 999.984375.
    expect(cardScrollColumns(999.984375, 1.2).video).toBe(4);
    expect(cardScrollColumns(999, 1.2).video).toBe(3);
  });

  it("has fewer video and promo columns", () => {
    expect(cardScrollColumns(1200, 1)).toEqual({ card: 4, video: 4, promo: 2 });
    expect(cardScrollColumns(300, 1)).toEqual({ card: 2, video: 2, promo: 1 });
    expect(cardScrollColumns(2000, 1)).toEqual({ card: 8, video: 6, promo: 4 });
  });
});

describe("mediaGridColumns", () => {
  it("switches on the layout width in rem, whatever the zoom", () => {
    expect(mediaGridColumns(383, 1)).toBe(1);
    expect(mediaGridColumns(384, 1)).toBe(2);
    expect(mediaGridColumns(512, 1)).toBe(3);
    expect(mediaGridColumns(768, 1)).toBe(4);
    expect(mediaGridColumns(1024, 1)).toBe(5);
    expect(mediaGridColumns(1280, 1)).toBe(6);
    expect(mediaGridColumns(576, 0.5, 24)).toBe(2);
    // ResizeObserver measures 512 at zoom 0.6 as 511.96875.
    expect(mediaGridColumns(511.96875, 0.6)).toBe(3);
    expect(mediaGridColumns(511, 0.6)).toBe(2);
  });
});

it("marks the player bar's right group when it is too narrow", () => {
  let resize = (_width: number) => {};
  vi.stubGlobal(
    "ResizeObserver",
    class {
      constructor(cb: (entries: object[]) => void) {
        resize = (width) => cb([{ contentRect: { width } }]);
      }
      observe() {}
      disconnect() {}
    },
  );
  const group = document.createElement("div");
  playerExtrasRef(group);
  const narrow = [399, 400, 308, 0, 470].map((width) => {
    resize(width);
    return group.hasAttribute("data-narrow");
  });
  vi.unstubAllGlobals();
  // 0 is a hidden window.
  expect(narrow).toEqual([true, false, true, true, false]);
});
