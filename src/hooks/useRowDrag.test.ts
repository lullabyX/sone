import { describe, expect, it } from "vitest";
import { autoScrollSpeed, dropTarget } from "./useRowDrag";

const rows = ["a", "b", "c", "d"].map((key, i) => ({
  key,
  top: 100 + i * 60,
  height: 60,
}));
const none = new Set<string>();

describe("dropTarget", () => {
  it("drops before the first row whose middle is below the pointer", () => {
    expect(dropTarget(rows, 120, new Set(["d"]))).toEqual({
      before: "a",
      lineY: 100,
    });
    expect(dropTarget(rows, 140, new Set(["d"]))).toEqual({
      before: "b",
      lineY: 160,
    });
    expect(dropTarget(rows, 129, new Set(["d"]))!.before).toBe("a");
  });

  it("skips dragged rows to the next undragged one", () => {
    expect(dropTarget(rows, 140, new Set(["b", "d"]))).toEqual({
      before: "c",
      lineY: 160,
    });
  });

  it("drops after the last row", () => {
    expect(dropTarget(rows, 330, new Set(["a"]))).toEqual({
      before: null,
      lineY: 340,
    });
    expect(dropTarget(rows, 270, new Set(["a", "d"]))).toEqual({
      before: null,
      lineY: 280,
    });
  });

  it("is null when the drop leaves the order as it is", () => {
    expect(dropTarget(rows, 150, new Set(["b"]))).toBeNull();
    expect(dropTarget(rows, 200, new Set(["b"]))).toBeNull();
    expect(dropTarget(rows, 150, new Set(["b", "c"]))).toBeNull();
    expect(dropTarget(rows, 330, new Set(["d"]))).toBeNull();
    expect(dropTarget([], 100, none)).toBeNull();
  });

  it("is a move when a dragged row isn't among the rows", () => {
    expect(dropTarget(rows, 200, new Set(["b", "elsewhere"]))).toEqual({
      before: "c",
      lineY: 220,
    });
  });
});

describe("autoScrollSpeed", () => {
  it("is 0 away from the edges", () => {
    expect(autoScrollSpeed(500, 0, 1000)).toBe(0);
    expect(autoScrollSpeed(64, 0, 1000)).toBe(0);
    expect(autoScrollSpeed(936, 0, 1000)).toBe(0);
  });

  it("scrolls up near the top and down near the bottom", () => {
    expect(autoScrollSpeed(40, 0, 1000)).toBeLessThan(0);
    expect(autoScrollSpeed(960, 0, 1000)).toBeGreaterThan(0);
    expect(autoScrollSpeed(10, 0, 1000)).toBeLessThan(
      autoScrollSpeed(50, 0, 1000),
    );
  });

  it("is capped at 24 per frame", () => {
    expect(autoScrollSpeed(0, 0, 1000)).toBe(-24);
    expect(autoScrollSpeed(-300, 0, 1000)).toBe(-24);
    expect(autoScrollSpeed(1000, 0, 1000)).toBe(24);
    expect(autoScrollSpeed(1400, 0, 1000)).toBe(24);
  });
});
