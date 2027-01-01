import { afterEach, describe, expect, it } from "vitest";
import filterRs from "../../../src-tauri/src/eq/filter.rs?raw";
import parseRs from "../../../src-tauri/src/eq/parse.rs?raw";
import type { Band } from "../../api/equalizer";
import { setFormatLocale } from "../../lib/localeFormat";
import {
  formatField,
  LIMITS,
  MAX_BANDS,
  newBand,
  readField,
  stepField,
} from "./bandFields";

afterEach(() => setFormatLocale("en", []));

const peak = (freq: number, gain = 3): Band => ({
  shape: "peak",
  freq,
  gain,
  q: 1,
});

it("has the backend's limits", () => {
  const range = (field: string) =>
    new RegExp(
      `\\(([-\\d._]+)\\.\\.=([\\d._]+)\\)\\.contains\\(&self\\.${field}\\)`,
    )
      .exec(filterRs)!
      .slice(1)
      .map((n) => Number(n.replace(/_/g, "")));
  expect(LIMITS).toEqual({
    freq: range("freq"),
    gain: range("gain"),
    q: range("q"),
  });
  expect(MAX_BANDS).toBe(Number(/MAX_BANDS: usize = (\d+)/.exec(parseRs)![1]));
});

it("shows what people need, no more", () => {
  expect(
    [20, 21.7, 105, 3300, 1234.56, 24000].map((v) => formatField("freq", v)),
  ).toEqual(["20", "21.7", "105", "3300", "1235", "24000"]);
  expect([5.5, 0, -0.04, -3.52].map((v) => formatField("gain", v))).toEqual([
    "+5.5",
    "0.0",
    "0.0",
    "-3.5",
  ]);
  expect([0.7, 1.414, 50].map((v) => formatField("q", v))).toEqual([
    "0.70",
    "1.41",
    "50.00",
  ]);
  setFormatLocale("de", []);
  expect(formatField("gain", 5.5)).toBe("+5,5");
});

describe("reading", () => {
  it.each([
    ["gain", "-3.5", -3.5],
    ["gain", "-3,5", -3.5],
    ["gain", "+3", 3],
    ["gain", " \u22123.5 ", -3.5],
    ["gain", "2.26", 2.3],
    ["q", ",71", 0.71],
    ["q", "0,707", 0.71],
    ["freq", "105", 105],
    ["freq", "21,7", 21.7],
    ["freq", "1000.", 1000],
    // As in Equalizer APO's texts.
    ["freq", "8,000", 8000],
    ["freq", "8.000", 8000],
    ["freq", "10 000", 10000],
    ["freq", "12\u202f500", 12500],
  ] as const)("%s %j", (field, text, value) => {
    expect(readField(field, text)).toBe(value);
  });

  it.each([
    "",
    " ",
    "-",
    "+",
    ".",
    "1e3",
    "NaN",
    "Infinity",
    "12a",
    "1.2.3",
    "--1",
  ])("%j is no number", (text) => {
    expect(readField("gain", text)).toBe("notNumber");
  });

  it.each([
    ["freq", "4.9"],
    ["freq", "24001"],
    ["freq", "-100"],
    ["gain", "30.1"],
    ["gain", "-31"],
    ["q", "0"],
    ["q", "0.09"],
    ["q", "50.1"],
  ] as const)("%s %s is out of range", (field, text) => {
    expect(readField(field, text)).toBe("outOfRange");
  });

  it("takes the limits themselves", () => {
    for (const field of ["freq", "gain", "q"] as const)
      for (const limit of LIMITS[field])
        expect(readField(field, String(limit))).toBe(limit);
  });
});

describe("stepping", () => {
  it.each([
    [1000, 1, false, 1020],
    [1000, 1, true, 1100],
    [60, 1, false, 61],
    [105, -1, false, 104],
    [3333, 1, false, 3350],
    [24000, 1, false, 24000],
    [23990, 1, true, 24000],
    [5, -1, true, 5],
  ] as const)("frequency %d, %d, large: %s", (from, direction, large, to) => {
    expect(stepField("freq", from, direction, large)).toBe(to);
  });

  it("always moves, and stays inside", () => {
    let freq = 5;
    for (let i = 0; freq < 24000; i++) {
      expect(i).toBeLessThan(1000);
      const next = stepField("freq", freq, 1, false);
      expect(next).toBeGreaterThan(freq);
      expect(next).toBeLessThanOrEqual(24000);
      freq = next;
    }
  });

  it("gain and Q", () => {
    expect(stepField("gain", -0.1, 1, false)).toBe(0);
    expect(stepField("gain", 5.5, 1, true)).toBe(6.5);
    expect(stepField("gain", 29.5, 1, true)).toBe(30);
    expect(stepField("q", 0.7, 1, false)).toBe(0.75);
    expect(stepField("q", 0.7, -1, true)).toBe(0.2);
    expect(stepField("q", 0.12, -1, false)).toBe(0.1);
  });
});

describe("a new adjustment", () => {
  it("changes nothing yet", () => {
    expect(newBand([])).toEqual({ shape: "peak", freq: 1000, gain: 0, q: 1 });
  });

  it("isn't put on top of another one", () => {
    const bands: Band[] = [];
    for (let i = 0; i < MAX_BANDS; i++) bands.push(newBand(bands));
    const freqs = bands.map((b) => b.freq).sort((a, b) => a - b);
    expect(new Set(freqs).size).toBe(MAX_BANDS);
    expect(freqs[0]).toBeGreaterThanOrEqual(20);
    expect(freqs[MAX_BANDS - 1]).toBeLessThanOrEqual(20000);
    expect(newBand([peak(1000)]).freq).not.toBe(1000);
    expect(newBand([peak(5), peak(24000)]).freq).toBe(1000);
  });
});
