import type { Band } from "../../api/equalizer";
import { formatFixed } from "../../lib/localeFormat";

export type Field = "freq" | "gain" | "q";
export type FieldProblem = "notNumber" | "outOfRange";

/** As `Band::in_range` in the backend. */
export const LIMITS: Record<Field, readonly [min: number, max: number]> = {
  freq: [5, 24000],
  gain: [-30, 30],
  q: [0.1, 50],
};
export const MAX_BANDS = 32;

const digitsOf = (field: Field, value: number) =>
  field === "q" ? 2 : field === "gain" || value < 1000 ? 1 : 0;

/** As exact as it is shown, so what people see is what they hear. */
function tidy(field: Field, value: number): number {
  const scale = 10 ** digitsOf(field, value);
  // Adding zero turns -0 into 0.
  return Math.round(value * scale) / scale + 0;
}

/** Tidy and within the limits. */
export function fit(field: Field, value: number): number {
  const [min, max] = LIMITS[field];
  return tidy(field, Math.max(min, Math.min(max, value)));
}

/** 105 → "105", 21.7 → "21.7", 3 dB → "+3.0", 0.7 → "0.70" */
export function formatField(field: Field, value: number): string {
  const v = tidy(field, value);
  if (field === "freq") return formatFixed(v, Number.isInteger(v) ? 0 : 1);
  const sign = field === "gain" && v > 0 ? "+" : "";
  return sign + formatFixed(v, digitsOf(field, v));
}

/** What someone typed, with a point or a comma. As in Equalizer APO's texts,
 *  "8,000" is a frequency of 8 kHz. */
export function readField(field: Field, text: string): number | FieldProblem {
  let plain = text.replace(/\s/g, "").replace(/[\u2212\u2013]/, "-");
  if (field === "freq") plain = plain.replace(/^(\d{1,2})[.,](\d{3})$/, "$1$2");
  plain = plain.replace(",", ".");
  if (!/^[+-]?(\d+\.?\d*|\.\d+)$/.test(plain)) return "notNumber";
  const value = tidy(field, Number(plain));
  const [min, max] = LIMITS[field];
  return value >= min && value <= max ? value : "outOfRange";
}

/** The nearest of 1, 2, 5, 10, 20 and so on. */
function round125(value: number): number {
  const power = 10 ** Math.floor(Math.log10(value));
  const first = value / power;
  return (first < 1.5 ? 1 : first < 3.5 ? 2 : first < 7.5 ? 5 : 10) * power;
}

/** One step up or down: about 2 % of a frequency, or 10 % for a large one. */
export function stepField(
  field: Field,
  value: number,
  direction: 1 | -1,
  isLarge: boolean,
): number {
  if (field === "gain")
    return fit(field, value + direction * (isLarge ? 1 : 0.1));
  if (field === "q")
    return fit(field, value + direction * (isLarge ? 0.5 : 0.05));
  const step = Math.max(0.1, round125(value * (isLarge ? 0.1 : 0.02)));
  // To the next multiple of the step. The bit more is for 0.3 / 0.1.
  const count = value / step;
  const next =
    direction > 0 ? Math.floor(count + 1 + 1e-6) : Math.ceil(count - 1 - 1e-6);
  return fit(field, next * step);
}

const LOWEST = 20;
const HIGHEST = 20000;
const USUAL = 1000;

/** One that changes nothing yet, at 1 kHz or, if that is taken, in the middle
 *  of the widest gap. */
export function newBand(bands: Band[]): Band {
  const taken = bands
    .map((b) => b.freq)
    .filter((f) => f > LOWEST && f < HIGHEST)
    .sort((a, b) => a - b);
  let freq = USUAL;
  if (taken.some((f) => Math.abs(Math.log2(f / USUAL)) < 1 / 3)) {
    const edges = [LOWEST, ...taken, HIGHEST];
    const gaps = edges.slice(1).map((to, i) => to / edges[i]);
    const widest = gaps.indexOf(Math.max(...gaps));
    const middle = Math.sqrt(edges[widest] * edges[widest + 1]);
    freq = Number(middle.toPrecision(2));
  }
  return { shape: "peak", freq, gain: 0, q: 1 };
}
