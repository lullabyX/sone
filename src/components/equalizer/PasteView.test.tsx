import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent } from "@testing-library/react";

vi.mock("@tauri-apps/api/core", async (original) => ({
  ...(await original<object>()),
  invoke: vi.fn(),
}));
vi.mock("@tauri-apps/api/event", async (original) => ({
  ...(await original<object>()),
  listen: () => Promise.resolve(() => {}),
}));

import {
  answers,
  button,
  click,
  eqButton,
  inPanel,
  key,
  mockBackend,
  openPanel,
  panel,
  sent,
  sentBy,
  type,
} from "./testPanel";
import { outputView } from "./testState";

beforeEach(() => {
  vi.useFakeTimers();
  mockBackend();
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

const TEXT = "Preamp: -6 dB\nFilter 1: ON PK Fc 200 Hz Gain -3 dB Q 1.4";
const field = (name: string) =>
  inPanel().getByRole<HTMLInputElement>("textbox", { name });
const area = () => field("Preset text");
const text = () => panel()!.textContent;
const isMain = () => inPanel().queryAllByRole("slider").length === 5;

const goToPaste = async () => {
  await click(button(/^Choose/));
  await click(button("Paste a preset"));
};
async function openPaste() {
  const view = await openPanel();
  await goToPaste();
  return view;
}

it("suggests a name and says what happens to the level", async () => {
  await openPaste();
  expect(field("Preset name").value).toBe("Custom correction");
  expect(text()).toContain("SONE sets the level itself");
  expect(text()).toContain('AutoEq\'s "ParametricEQ" text');
  expect(document.activeElement).toBe(area());
});

it("uses the text, without a name if the suggested one stays", async () => {
  await openPaste();
  await type(area(), TEXT);
  await click(button("Use this preset"));
  expect(sent).toEqual([
    ["eq_paste", { output: "usb:dac", name: "", text: TEXT }],
  ]);
  expect(isMain()).toBe(true);
});

it("uses the name that was typed, also with Enter", async () => {
  await openPaste();
  await type(area(), TEXT);
  await type(field("Preset name"), " For the train ");
  await act(
    async () => void fireEvent.submit(field("Preset name").closest("form")!),
  );
  expect(sentBy("eq_paste")[0].name).toBe("For the train");
});

it("needs a text", async () => {
  await openPaste();
  await type(area(), "  \n");
  expect(button("Use this preset")).toHaveProperty("disabled", true);
});

it.each<[string, unknown, string]>([
  [
    "a line it can't read",
    { kind: "unreadableLine", line: 2, text: "<img src=x> $t(common:play)" },
    "Line 2 can't be read: <img src=x> $t(common:play)",
  ],
  [
    "the wrong text from AutoEq",
    { kind: "unreadableLine", line: 1, text: "GraphicEQ: 20 -7.6; 21 -7.6" },
    'Line 1 is "GraphicEQ", which SONE can\'t read. Use the text called "ParametricEQ" instead.',
  ],
  [
    "too many adjustments",
    { kind: "tooManyBands", max: 32 },
    "A preset can have at most 32 adjustments",
  ],
  [
    "nothing in it",
    { kind: "nothingToRead" },
    "No adjustments found in this text",
  ],
  ["anything else", "invalid args `text`", "An unexpected error occurred"],
])("explains %s and keeps the text", async (_, error, message) => {
  answers.eq_paste = () => Promise.reject(error);
  await openPaste();
  await type(area(), TEXT);
  await click(button("Use this preset"));
  expect(inPanel().getByRole("alert").textContent).toBe(message);
  expect(area().value).toBe(TEXT);
  expect(document.querySelector("img[src=x]")).toBeNull();
  await type(area(), TEXT + " ");
  expect(inPanel().queryByRole("alert")).toBeNull();
});

it("keeps the draft when the panel closes, and forgets it once used", async () => {
  await openPaste();
  await type(area(), TEXT);
  await type(field("Preset name"), "Train");
  await key("Escape");
  expect(inPanel().getByRole("combobox")).toBeTruthy();
  await click(eqButton());
  expect(panel()).toBeNull();
  await click(eqButton());
  await goToPaste();
  expect(area().value).toBe(TEXT);
  expect(field("Preset name").value).toBe("Train");
  await click(button("Use this preset"));
  await goToPaste();
  expect(area().value).toBe("");
  expect(field("Preset name").value).toBe("Custom correction");
});

it("goes to the output it was opened for", async () => {
  const { becomes } = await openPaste();
  await type(area(), TEXT);
  await becomes({ current: outputView({ key: "speakers", name: "Speakers" }) });
  expect(area().value).toBe(TEXT);
  expect(text()).toContain("For iFi Zen DAC");
  await click(button("Use this preset"));
  expect(sentBy("eq_paste")[0].output).toBe("usb:dac");
});
