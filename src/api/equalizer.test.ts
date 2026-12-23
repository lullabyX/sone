import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => Promise.resolve(null)),
}));

import rust from "../../src-tauri/src/commands/equalizer.rs?raw";
import errors from "../../src-tauri/src/eq/mod.rs?raw";
import { loadLanguage } from "../i18n";
import en from "../i18n/locales/en/errors.json";
import * as eq from "./equalizer";
import { eqErrorText } from "./equalizer";

beforeEach(() => vi.mocked(invoke).mockClear());
afterEach(() => loadLanguage("en"));

const camel = (name: string) =>
  name.replace(/_(\w)/g, (_, c: string) => c.toUpperCase());

/** Command → its arguments, as Rust declares them. */
const declared = Object.fromEntries(
  [
    ...rust.matchAll(
      /#\[tauri::command.*\]\npub (?:async )?fn (\w+)\(([^)]*)\)/g,
    ),
  ].map(([, name, args]) => [
    name,
    [...args.matchAll(/(\w+): (?!State)/g)].map((m) => camel(m[1])).sort(),
  ]),
);

it("has one wrapper per command, with the arguments Rust expects", async () => {
  const wrappers = Object.entries(eq).filter(
    ([name]) => name !== "eqErrorText",
  ) as [string, (...args: unknown[]) => unknown][];
  for (const [, wrapper] of wrappers) await wrapper("a", "b", "c");
  const sent = Object.fromEntries(
    vi
      .mocked(invoke)
      .mock.calls.map(([name, args]) => [name, Object.keys(args ?? {}).sort()]),
  );
  expect(Object.keys(declared)).toHaveLength(20);
  expect(sent).toEqual(declared);
  expect(wrappers.map(([name]) => name).sort()).toEqual(
    Object.keys(declared).map(camel).sort(),
  );
});

it("has a text for every error", () => {
  const body = /enum EqError \{([^]*?)\n\}/.exec(errors)![1];
  const kinds = [...body.matchAll(/^ {4}([A-Z]\w*)/gm)].map(
    ([, name]) => name[0].toLowerCase() + name.slice(1),
  );
  expect(kinds).toHaveLength(12);
  expect(Object.keys(en.equalizer).sort()).toEqual(kinds.sort());
});

it("says what went wrong, in the person's language", async () => {
  expect(eqErrorText({ kind: "listsUnavailable" })).toBe(
    "Couldn't load the headphone list",
  );
  expect(eqErrorText({ kind: "tooManyBands", max: 32 })).toContain("32");
  await loadLanguage("de");
  expect(
    eqErrorText({ kind: "unreadableLine", line: 3, text: "GraphicEQ: 20 0" }),
  ).toBe("Zeile 3 ist nicht lesbar: GraphicEQ: 20 0");
});

it("shows a pasted line as it is", () => {
  const text = "$t(common:play) {{line}} <b>&amp;</b>";
  expect(eqErrorText({ kind: "unreadableLine", line: 1, text })).toContain(
    text,
  );
});

it.each([
  "invalid args `taste` for command `eq_set_taste`",
  new Error("boom"),
  { kind: "somethingNew" },
  { kind: 5 },
  { kind: "" },
  null,
  undefined,
])("has a general text for anything else: %s", (err) => {
  expect(eqErrorText(err)).toBe("An unexpected error occurred");
});
