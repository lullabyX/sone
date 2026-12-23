import { afterAll, expect, it } from "vitest";
import i18n, { loadLanguage } from "../../i18n";
import type { LanguageCode } from "../../i18n/languages";
import { setFormatLocale } from "../../lib/localeFormat";
import { formatTvOverscan } from "./TvMarginCalibration";

async function use(code: LanguageCode) {
  await loadLanguage(code);
  setFormatLocale(code, []);
}

afterAll(() => use("en"));

const NBSP = "\u00a0";

it.each<[LanguageCode, string, string]>([
  ["en", "5 %", "2.5 % × 1 %"],
  ["de", `5${NBSP}%`, `2,5${NBSP}% × 1${NBSP}%`],
  ["es", `5${NBSP}%`, `2,5${NBSP}% × 1${NBSP}%`],
  ["pt-BR", "5%", "2,5% × 1%"],
  ["pl", "5%", "2,5% × 1%"],
  ["fr", `5${NBSP}%`, `2,5${NBSP}% × 1${NBSP}%`],
  ["it", "5%", "2,5% × 1%"],
  ["sv", `5${NBSP}%`, `2,5${NBSP}% × 1${NBSP}%`],
])("writes the margin the way %s does", async (code, same, different) => {
  await use(code);
  expect(formatTvOverscan({ x: 5, y: 5 })).toBe(same);
  expect(formatTvOverscan({ x: 2.5, y: 1 })).toBe(different);
  const sides = i18n.t("tv:screenMargin.sides", { x: 2.5, y: 1 });
  const [x, y] = different.split(" × ");
  expect(sides).toContain(x);
  expect(sides).toContain(y);
});
