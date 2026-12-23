import { expect, it } from "vitest";

const LABEL_SELECTOR = /\[\s*(?:title|aria-label)[~|^$*]?=(?!""|'')[^\]\n]*\]/g;

const sources = Object.entries(
  import.meta.glob("/src/**/*.{ts,tsx,css}", {
    query: "?raw",
    import: "default",
    eager: true,
  }) as Record<string, string>,
).filter(([path]) => !/\.test\.tsx?$/.test(path));

it("no selector finds a control by its label, which changes with the language", () => {
  const found = sources.flatMap(([path, source]) =>
    (source.match(LABEL_SELECTOR) ?? []).map((m) => `${path}: ${m}`),
  );
  expect(found).toEqual([]);
});

it("reads the code and the styles", () => {
  const read = (end: string) =>
    sources.filter(([path, source]) => path.endsWith(end) && source).length;
  expect(read(".tsx")).toBeGreaterThan(50);
  expect(read("/tv.css")).toBe(1);
});

it.each([
  [`'[aria-label="Filter"]'`, true],
  [`"input[type='range'][aria-label='Volume']"`, true],
  [`button[title="Shuffle"],`, true],
  ["`[title^=${name}]`", true],
  [`[title]:not([title=""])`, false],
  [`<button aria-label="Filter" title="Filter">`, false],
  [`const [title = "Untitled"] = names;`, false],
])("%s", (source, isLabelSelector) => {
  expect(source.search(LABEL_SELECTOR) >= 0).toBe(isLabelSelector);
});
