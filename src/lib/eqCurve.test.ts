import { describe, expect, it } from "vitest";
import rows from "../../src-tauri/src/eq/fixtures/response.json";
import type { Band } from "../api/equalizer";
import { curvePath, DOTS, dbToY, freqToX, rangeFor, reachDb } from "./eqCurve";

const peak = (freq: number, gain: number, q = 1): Band => ({
  shape: "peak",
  freq,
  gain,
  q,
});

/** The points of a path. */
const points = (path: string) =>
  path
    .slice(1)
    .split("L")
    .map((p) => p.split(",").map(Number));

/** How high the curve is at a frequency, in dB. */
function dbAt(bands: Band[], freq: number): number {
  const [w, h, range] = [1000, 2e6, 100];
  // Something that changes nothing still gets a point.
  const path = points(curvePath([...bands, peak(freq, 0)], w, h, range));
  const x = freqToX(freq, w);
  const away = ([px]: number[]) => Math.abs(px - x);
  const [, y] = path.reduce((a, b) => (away(b) < away(a) ? b : a));
  return range * (1 - y / (h / 2));
}

describe("the height of the curve", () => {
  it("agrees with the filters that change the sound", () => {
    const drawn = rows.filter((r) => r.rate === 48000);
    expect(drawn).toHaveLength(36);
    const wrong = drawn.filter(
      ({ at, db, ...band }) =>
        !(Math.abs(dbAt([band as Band], at) - db) <= 0.001),
    );
    expect(wrong).toEqual([]);
  });

  it("adds bands up", () => {
    const [a, b] = [peak(200, 4), peak(300, -7)];
    expect(dbAt([a, b], 250)).toBeCloseTo(dbAt([a], 250) + dbAt([b], 250), 4);
  });

  it("is 0 without bands", () => {
    expect(dbAt([], 1000)).toBe(0);
    expect(dbAt([peak(1000, 0)], 1000)).toBe(0);
  });

  it("leaves out bands the sample rate has no room for", () => {
    expect(dbAt([peak(24000, 6)], 19000)).toBe(0);
    expect(dbAt([peak(23900, 6)], 19000)).toBeGreaterThan(0.001);
  });
});

describe("curvePath", () => {
  it("is a straight line in the middle without bands", () => {
    const path = points(curvePath([], 300, 180, 15));
    expect(path[0]).toEqual([0, 90]);
    expect(path[path.length - 1]).toEqual([300, 90]);
    expect(path.every(([, y]) => y === 90)).toBe(true);
  });

  it("goes through the value of a band at its frequency", () => {
    const path = points(curvePath([peak(1000, 7.5)], 300, 180, 15));
    const x = freqToX(1000, 300);
    const [, y] = path.find((p) => Math.abs(p[0] - x) < 0.01)!;
    expect(y).toBeCloseTo(45, 1);
  });

  it("doesn't miss a peak narrower than its steps", () => {
    const path = points(curvePath([peak(1011, 12, 50)], 100, 200, 20));
    expect(Math.min(...path.map(([, y]) => y))).toBeCloseTo(40, 0);
  });

  it("runs from left to right, also with a band beyond the edges", () => {
    const bands = [peak(10, 5), peak(900, 3), peak(23000, 5)];
    const xs = points(curvePath(bands, 251, 180, 15)).map(([x]) => x);
    expect(xs).toEqual([...xs].sort((a, b) => a - b));
    expect([xs[0], xs[xs.length - 1]]).toEqual([0, 251]);
  });

  it.each([
    { freq: NaN },
    { freq: Infinity },
    { freq: 0 },
    { freq: -100 },
    { q: NaN },
    { q: Infinity },
    { q: 0 },
    { q: -1 },
    { gain: NaN },
    { gain: Infinity },
  ])("leaves out a band with %o", (bad) => {
    const good = peak(900, 6);
    for (const shape of ["peak", "lowShelf", "highShelf"] as const) {
      const bands = [{ ...peak(300, 5), shape, ...bad }, good];
      expect(curvePath(bands, 251, 180, 15)).toBe(
        curvePath([good], 251, 180, 15),
      );
      expect(reachDb(bands)).toBe(reachDb([good]));
    }
  });

  it("draws nothing before the size is known", () => {
    expect(curvePath([peak(1000, 6)], 0, 180, 15)).toBe("");
  });
});

it("spreads 20 Hz to 20 kHz evenly by ear", () => {
  expect(freqToX(20, 300)).toBe(0);
  expect(freqToX(200, 300)).toBeCloseTo(100, 9);
  expect(freqToX(20000, 300)).toBeCloseTo(300, 9);
  expect([dbToY(10, 200, 10), dbToY(0, 200, 10), dbToY(-5, 200, 10)]).toEqual([
    0, 100, 150,
  ]);
});

it("has the five dots, drawn where their height is their value", () => {
  expect(DOTS.map((d) => [d.name, d.shape, d.freq, d.q, d.drawAt])).toEqual([
    ["deep", "lowShelf", 70, 0.7, 30],
    ["bass", "peak", 220, 0.9, 220],
    ["voices", "peak", 900, 0.9, 900],
    ["detail", "peak", 3400, 0.9, 3400],
    ["air", "highShelf", 9000, 0.7, 16000],
  ]);
  for (const { drawAt, shape, freq, q } of DOTS) {
    const db = dbAt([{ shape, freq, q, gain: 10 }], drawAt);
    expect(Math.abs(db - 10)).toBeLessThan(0.8);
  }
});

describe("the scale", () => {
  it("knows how far a curve goes, also between its steps", () => {
    expect(reachDb([])).toBe(0);
    expect(reachDb([peak(1234, -21, 40)])).toBeCloseTo(21, 1);
    // Two on the same spot add up.
    expect(reachDb([peak(1000, 8), peak(1000, 8)])).toBeCloseTo(16, 1);
    // One takes away what the other adds, but its point is still at 8.
    expect(reachDb([peak(1000, 8), peak(1000, -8)])).toBeCloseTo(8, 1);
  });

  it.each([
    [0, 12],
    [10.7, 12],
    [11, 18],
    [-21, 24],
    [30, 36],
  ])("shows %d dB within %d", (gain, range) =>
    expect(rangeFor([peak(1000, gain)])).toBe(range),
  );

  it("has room for the sum of many", () => {
    const many = Array.from({ length: 32 }, () => peak(1000, 30));
    const range = rangeFor(many);
    expect(range).toBeGreaterThan(960);
    expect(range).toBeLessThan(2000);
  });

  it("stays as it is until something is far too small for it", () => {
    expect(rangeFor([peak(1000, 15)], 36)).toBe(36);
    expect(rangeFor([peak(1000, 14)], 36)).toBe(18);
    expect(rangeFor([], 36)).toBe(12);
    expect(rangeFor([peak(1000, 1)], 12)).toBe(12);
  });
});
