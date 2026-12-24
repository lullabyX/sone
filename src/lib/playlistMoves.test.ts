import { describe, expect, it } from "vitest";
import {
  applyStep,
  moveBlock,
  needsEnd,
  nudge,
  planMoves,
  type MoveStep,
} from "./playlistMoves";

function mulberry32(seed: number) {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

const apply = (order: string[], steps: MoveStep[]) =>
  steps.reduce(applyStep, order);

describe("moveBlock", () => {
  it("inserts the moved ids, in order, before the target or at the end", () => {
    const o = ["a", "b", "c", "d", "e"];
    expect(moveBlock(o, new Set(["b", "d"]), "a")).toEqual([
      "b",
      "d",
      "a",
      "c",
      "e",
    ]);
    expect(moveBlock(o, new Set(["b", "d"]), null)).toEqual([
      "a",
      "c",
      "e",
      "b",
      "d",
    ]);
    expect(() => moveBlock(o, new Set(["b", "d"]), "b")).toThrow();
  });

  it("treats two entries of one song as different rows", () => {
    expect(moveBlock(["x1", "y", "x2"], new Set(["x2"]), "x1")).toEqual([
      "x2",
      "x1",
      "y",
    ]);
  });
});

describe("applyStep", () => {
  it("places the entries in the step's order, not their current one", () => {
    expect(
      applyStep(["c", "d", "b", "a"], { ids: ["a", "b"], before: "c" }),
    ).toEqual(["a", "b", "c", "d"]);
    expect(
      applyStep(["b", "a", "c"], { ids: ["a", "b"], before: null }),
    ).toEqual(["c", "a", "b"]);
  });
});

describe("nudge", () => {
  it("swaps each moved run with its unmoved neighbour, keeping edges", () => {
    expect(nudge(["a", "b", "c", "d"], new Set(["c"]), -1)).toEqual([
      "a",
      "c",
      "b",
      "d",
    ]);
    expect(nudge(["a", "b", "c", "d"], new Set(["a", "c"]), -1)).toEqual([
      "a",
      "c",
      "b",
      "d",
    ]);
    expect(nudge(["a", "b", "c", "d"], new Set(["b", "c"]), 1)).toEqual([
      "a",
      "d",
      "b",
      "c",
    ]);
  });
});

describe("planMoves", () => {
  it("plans nothing when the order is unchanged", () => {
    const o = ["a", "b", "c"];
    expect(planMoves(o, o, new Set(["b"]))).toEqual([]);
  });

  it("flags steps that go to the end", () => {
    expect(needsEnd([{ ids: ["a"], before: null }])).toBe(true);
    expect(needsEnd([{ ids: ["a"], before: "b" }])).toBe(false);
  });

  it("replays forward and back for random moves", () => {
    const rand = mulberry32(0x5eed);
    const int = (n: number) => Math.floor(rand() * n);
    for (let c = 0; c < 200; c++) {
      const from = Array.from({ length: 1 + int(30) }, (_, i) => `e${i}`);
      const m = new Set(from.filter(() => rand() < 0.35));
      const unmoved = from.filter((id) => !m.has(id));
      let to = from;
      const kind = int(3);
      if (kind !== 1) {
        const k = int(unmoved.length + 1);
        to = moveBlock(to, m, k === unmoved.length ? null : unmoved[k]);
      }
      if (kind !== 0) {
        const n = 1 + int(5);
        for (let i = 0; i < n; i++) to = nudge(to, m, rand() < 0.5 ? -1 : 1);
      }
      const ctx = JSON.stringify({ c, from, to, m: [...m] });
      const forward = planMoves(from, to, m);
      expect(apply(from, forward), ctx).toEqual(to);
      expect(apply(to, planMoves(to, from, m)), ctx).toEqual(from);
      for (const s of forward) {
        expect(s.ids.length, ctx).toBeGreaterThan(0);
        expect(s.before === null || !s.ids.includes(s.before), ctx).toBe(true);
      }
    }
  });
});
