import type { Band, Shape } from "../api/equalizer";

/** The five dots, as in `eq/filter.rs`. `drawAt` is where the curve is as high
 *  as the dot's value; at a shelf's own frequency it is only half as high. */
export const DOTS: readonly {
  name: "deep" | "bass" | "voices" | "detail" | "air";
  shape: Shape;
  freq: number;
  q: number;
  drawAt: number;
}[] = [
  { name: "deep", shape: "lowShelf", freq: 70, q: 0.7, drawAt: 30 },
  { name: "bass", shape: "peak", freq: 220, q: 0.9, drawAt: 220 },
  { name: "voices", shape: "peak", freq: 900, q: 0.9, drawAt: 900 },
  { name: "detail", shape: "peak", freq: 3400, q: 0.9, drawAt: 3400 },
  { name: "air", shape: "highShelf", freq: 9000, q: 0.7, drawAt: 16000 },
];

const RATE = 48000;
const LOWEST = 20;
const HIGHEST = 20000;
const STEP_PX = 2;

/** Three coefficients each. */
type Filter = { over: number[]; under: number[] };

/** Audio EQ Cookbook (RBJ), the Q variants, as in `eq/filter.rs`. */
function design({ shape, freq, gain, q }: Band, rate: number): Filter {
  const w = (2 * Math.PI * freq) / rate;
  const cos = Math.cos(w);
  const a = 10 ** (gain / 40);
  const alpha = Math.sin(w) / (2 * q);
  if (shape === "peak")
    return {
      over: [1 + alpha * a, -2 * cos, 1 - alpha * a],
      under: [1 + alpha / a, -2 * cos, 1 - alpha / a],
    };
  const k = 2 * Math.sqrt(a) * alpha;
  const [up, down] = [a + 1, a - 1];
  // A high shelf is a low shelf seen from the other end.
  const s = shape === "lowShelf" ? 1 : -1;
  return {
    over: [
      a * (up - s * down * cos + k),
      2 * s * a * (down - s * up * cos),
      a * (up - s * down * cos - k),
    ],
    under: [
      up + s * down * cos + k,
      -2 * s * (down + s * up * cos),
      up + s * down * cos - k,
    ],
  };
}

/** A field being edited can hold any number. */
const isUsable = ({ freq, gain, q }: Band) =>
  freq > 0 && q > 0 && [freq, gain, q].every(Number.isFinite);

const designAll = (bands: Band[], rate: number) =>
  bands
    .filter((b) => isUsable(b) && b.gain !== 0 && b.freq < rate / 2)
    .map((b) => design(b, rate));

function sumDb(filters: Filter[], freq: number, rate: number): number {
  const w = (2 * Math.PI * freq) / rate;
  const [cos1, sin1] = [Math.cos(w), Math.sin(w)];
  const [cos2, sin2] = [Math.cos(2 * w), Math.sin(2 * w)];
  const power = ([c0, c1, c2]: number[]) =>
    (c0 + c1 * cos1 + c2 * cos2) ** 2 + (c1 * sin1 + c2 * sin2) ** 2;
  return filters.reduce(
    (db, f) => db + 10 * Math.log10(power(f.over) / power(f.under)),
    0,
  );
}

/** How much the bands raise or lower a frequency, in dB. */
export function responseDb(bands: Band[], freq: number, rate = RATE): number {
  return sumDb(designAll(bands, rate), freq, rate);
}

export const freqToX = (freq: number, w: number) =>
  (w * Math.log(freq / LOWEST)) / Math.log(HIGHEST / LOWEST);

export const dbToY = (db: number, h: number, rangeDb: number) =>
  (h / 2) * (1 - db / rangeDb);

const STEPS_PER_CURVE = 250;

/** How far the curve or an adjustment gets from the middle, in dB. */
export function reachDb(bands: Band[]): number {
  const filters = designAll(bands, RATE);
  const freqs = Array.from(
    { length: STEPS_PER_CURVE + 1 },
    (_, i) => LOWEST * (HIGHEST / LOWEST) ** (i / STEPS_PER_CURVE),
  );
  return Math.max(
    0,
    ...freqs.map((freq) => Math.abs(sumDb(filters, freq, RATE))),
    ...bands.filter(isUsable).flatMap(({ freq, gain }) => [
      Math.abs(gain),
      // A narrow peak would fall between two steps.
      Math.abs(sumDb(filters, freq, RATE)),
    ]),
  );
}

const SMALLEST_RANGE = 12;

/** How many dB a graph shows up and down, so that all of it fits. It takes 12,
 *  18, 24, 36, 48 and so on, and stays with `current` unless that is too small
 *  or much too big. */
export function rangeFor(bands: Band[], current = SMALLEST_RANGE): number {
  const reach = reachDb(bands);
  const fits = (range: number) => reach <= range * 0.9;
  if (fits(current) && (reach > current * 0.4 || current === SMALLEST_RANGE))
    return current;
  let range = SMALLEST_RANGE;
  while (!fits(range)) range *= Math.log2(range / 12) % 1 === 0 ? 3 / 2 : 4 / 3;
  return range;
}

/** The curve as an SVG path, `rangeDb` up and down from the middle. It can
 *  leave the top or bottom; the SVG clips it. */
export function curvePath(
  bands: Band[],
  w: number,
  h: number,
  rangeDb: number,
): string {
  if (w <= 0) return "";
  const filters = designAll(bands, RATE);
  const steps = Math.ceil(w / STEP_PX);
  const freqs = Array.from(
    { length: steps + 1 },
    (_, i) => LOWEST * (HIGHEST / LOWEST) ** (i / steps),
  );
  // A narrow peak would fall between two steps.
  for (const { freq } of bands.filter(isUsable))
    if (freq > LOWEST && freq < HIGHEST) freqs.push(freq);
  return `M${freqs
    .sort((a, b) => a - b)
    .map((freq) => {
      const y = dbToY(sumDb(filters, freq, RATE), h, rangeDb);
      return `${+freqToX(freq, w).toFixed(2)},${+y.toFixed(2)}`;
    })
    .join("L")}`;
}
