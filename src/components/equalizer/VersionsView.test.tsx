import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup } from "@testing-library/react";
import { openUrl } from "@tauri-apps/plugin-opener";

vi.mock("@tauri-apps/api/core", async (original) => ({
  ...(await original<object>()),
  invoke: vi.fn(),
}));
vi.mock("@tauri-apps/api/event", async (original) => ({
  ...(await original<object>()),
  listen: () => Promise.resolve(() => {}),
}));
vi.mock("@tauri-apps/plugin-opener", () => ({
  openUrl: vi.fn(() => Promise.resolve()),
}));

import { DISMISS_PRIORITY, registerDismissable } from "../../lib/dismissStack";
import {
  answers,
  button,
  byAutoEq,
  byOratory,
  click,
  eqButton,
  foundModel,
  inPanel,
  key,
  later,
  mockBackend,
  nameOf,
  openPanel,
  option,
  panel,
  pressKeyOn,
  searchBox,
  sent,
  sentBy,
  settle,
  type,
} from "./testPanel";
import { headphones, outputView } from "./testState";

const HD650 = foundModel("Sennheiser HD 650", [
  byOratory("hd650", "Harman Target"),
  byAutoEq("oratory", "oratory1990", "oratory1990"),
  byAutoEq("crinacle", "crinacle • 711", "crinacle"),
  byOratory("small", "Harman Target • 10 band graphic EQ", true),
]);
const LIKE_IT = { ...HD650.model, name: "Sennheiser HD 650 S", id: "hd650s" };
const CHOSEN = {
  presets: [headphones()],
  current: outputView({ preset: "opra:hd650" }),
};
let offs: (() => void)[];

beforeEach(() => {
  vi.useFakeTimers();
  mockBackend();
  vi.mocked(openUrl).mockClear();
  offs = [];
  answers.eq_load_lists = { incomplete: false };
  answers.eq_search = [LIKE_IT, HD650.model].map(({ id, name }) => ({
    id,
    name,
  }));
  answers.eq_model = HD650;
  answers.eq_pick = true;
});
afterEach(() => {
  offs.forEach((off) => off());
  cleanup();
  vi.useRealTimers();
});

async function openVersions(over: object = CHOSEN) {
  const view = await openPanel(over);
  await click(button("Other versions"));
  await settle();
  return view;
}
const text = () => panel()!.textContent;
const rows = () => [...panel()!.querySelectorAll("[data-row]")].map(nameOf);
const row = (name: string) =>
  [...panel()!.querySelectorAll<HTMLElement>("[data-row]")].find(
    (r) => nameOf(r) === name,
  )!;
const CRINACLE = "Preset by AutoEq, measured by crinacle 711";

it("lists all versions of the headphones, with their makers", async () => {
  await openVersions();
  expect(sentBy("eq_search")).toEqual([{ query: "Sennheiser HD 650" }]);
  expect(sentBy("eq_model")).toEqual([{ modelId: HD650.model.id }]);
  expect(rows()).toEqual([
    "Preset by oratory1990 via OPRA Harman Target",
    "Preset by AutoEq, measured by oratory1990",
    CRINACLE,
    "Preset by oratory1990 via OPRA Harman Target • 10 band graphic EQ",
  ]);
  const shown = text()!;
  expect(shown).toContain("Recommended");
  expect(shown.indexOf("Less accurate")).toBeGreaterThan(shown.indexOf("711"));
  expect(shown).toContain("Made for simpler equalizers");
});

it("links to the maker without choosing the version", async () => {
  await openVersions();
  await click(inPanel().getAllByRole("link", { name: "AutoEq" })[1]);
  expect(openUrl).toHaveBeenCalledWith("https://example.org/crinacle");
  expect(sentBy("eq_pick")).toEqual([]);
});

it("tries a version on click and marks the one in use", async () => {
  const { becomes } = await openVersions();
  const inUse = () =>
    rows().filter((r) => row(r).getAttribute("aria-current") === "true");
  expect(inUse()).toEqual(["Preset by oratory1990 via OPRA Harman Target"]);
  await click(row(CRINACLE));
  expect(sentBy("eq_pick")).toEqual([
    { output: "usb:dac", versionId: "autoeq:crinacle", trial: true },
  ]);
  await becomes({
    presets: [
      headphones(),
      headphones({
        id: "autoeq:crinacle",
        version: "crinacle • 711",
        trial: true,
      }),
    ],
    current: outputView({ preset: "autoeq:crinacle" }),
  });
  expect(inUse()).toEqual([CRINACLE]);
  expect(inPanel().getAllByRole("img", { name: "In use" })).toHaveLength(1);
  expect(rows()).toHaveLength(4);
  expect(sentBy("eq_end_trial")).toEqual([]);
});

it("shows the download of the newest click only", async () => {
  const older = later<boolean>();
  answers.eq_pick = ({ versionId }: { versionId?: string }) =>
    versionId === "autoeq:crinacle" ? older.promise : later().promise;
  await openVersions();
  const busy = () =>
    rows().filter((r) => row(r).getAttribute("aria-busy") === "true");
  await click(row(CRINACLE));
  expect(busy()).toEqual([CRINACLE]);
  await click(row("Preset by AutoEq, measured by oratory1990"));
  older.reject({ kind: "presetUnavailable" });
  await settle();
  expect(busy()).toEqual(["Preset by AutoEq, measured by oratory1990"]);
  expect(document.querySelector(".sone-toasts")).toBeNull();
});

it("can be compared with the original", async () => {
  await openVersions({ ...CHOSEN, canHold: true });
  expect(button("Hold for original").getAttribute("aria-disabled")).toBe(
    "false",
  );
});

describe("the trial ends once", () => {
  const opens = (priority: number) =>
    act(async () => void offs.push(registerDismissable(priority, () => {})));

  it.each<[string, (view: Awaited<ReturnType<typeof openPanel>>) => unknown]>([
    ["with the back button", () => click(button("Back"))],
    ["with Escape", () => key("Escape")],
    ["with the equalizer button", () => click(eqButton())],
    ["with a click elsewhere", () => click(document.querySelector("main")!)],
    ["when a dialog opens", () => opens(DISMISS_PRIORITY.modal)],
    ["when the fullscreen player opens", () => opens(DISMISS_PRIORITY.overlay)],
    ["when the player bar goes away", (view) => view.unmount()],
    [
      "when bit-perfect is switched on",
      (view) => view.becomes({ status: "bitPerfect" }),
    ],
    [
      "when the output changes, also if the view is left afterwards",
      async (view) => {
        await view.becomes({
          current: outputView({ key: "speakers", name: "Speakers" }),
        });
        expect(sentBy("eq_end_trial")).toHaveLength(1);
        expect(text()).toContain("For iFi Zen DAC");
        await key("Escape");
      },
    ],
  ])("%s", async (_, leave) => {
    const view = await openVersions();
    await click(row(CRINACLE));
    expect(sentBy("eq_end_trial")).toEqual([]);
    await leave(view);
    await settle(50);
    expect(sentBy("eq_end_trial")).toHaveLength(1);
    expect(sent[sent.length - 1][0]).toBe("eq_end_trial");
  });

  it("again after trying another one for the output it was", async () => {
    const { becomes } = await openVersions();
    await becomes({
      current: outputView({ key: "speakers", name: "Speakers" }),
    });
    await click(row(CRINACLE));
    expect(sentBy("eq_pick")[0].output).toBe("usb:dac");
    expect(row(CRINACLE).getAttribute("aria-current")).toBe("true");
    await key("Escape");
    await settle(50);
    expect(sentBy("eq_end_trial")).toHaveLength(2);
  });
});

it("says so if there is only one, and doesn't offer it again", async () => {
  answers.eq_model = foundModel("Sennheiser HD 650", [
    byOratory("hd650", "Harman Target"),
  ]);
  const { becomes } = await openVersions();
  expect(text()).toContain("This is the only version for these headphones.");
  await becomes({
    ...CHOSEN,
    presets: [headphones({ hasOtherVersions: false })],
  });
  await key("Escape");
  expect(
    inPanel().queryByRole("button", { name: "Other versions" }),
  ).toBeNull();
});

it("needs no search for headphones chosen just before", async () => {
  answers.eq_model = HD650;
  const { becomes } = await openPanel();
  await click(button(/^Choose/));
  await type(searchBox(), "hd");
  await click(option("Sennheiser HD 650"));
  await becomes(CHOSEN);
  const before = sent.length;
  await click(button("Other versions"));
  expect(rows()).toHaveLength(4);
  expect(sent).toHaveLength(before);
});

it("says when the list can't be loaded, and tries again", async () => {
  answers.eq_load_lists = () => Promise.reject({ kind: "listsUnavailable" });
  await openVersions();
  expect(text()).toContain("Couldn't load the headphone list");
  answers.eq_load_lists = { incomplete: false };
  await click(button("Try again"));
  await settle();
  expect(sentBy("eq_load_lists")).toEqual([{ retry: false }, { retry: true }]);
  expect(rows()).toHaveLength(4);
});

it("says when the headphones are no longer listed", async () => {
  answers.eq_search = [LIKE_IT];
  await openVersions();
  expect(text()).toContain("These headphones are no longer in the list");
});

it("doesn't say so while part of the list is missing", async () => {
  answers.eq_search = [LIKE_IT];
  answers.eq_load_lists = { incomplete: true };
  await openVersions();
  expect(text()).not.toContain("no longer in the list");
  expect(text()).toContain("Couldn't load the headphone list");
  expect(button("Try again")).toBeTruthy();
});

it("is offered unless it is known that there are none", async () => {
  const { becomes } = await openPanel(CHOSEN);
  const offered = () =>
    inPanel().queryByRole("button", { name: "Other versions" }) !== null;
  for (const [hasOtherVersions, expected] of [
    [true, true],
    [false, false],
    [null, true],
  ] as const) {
    await becomes({ ...CHOSEN, presets: [headphones({ hasOtherVersions })] });
    expect(offered()).toBe(expected);
  }
  expect(sent).toEqual([]);
});

it("can be walked through with the arrow keys", async () => {
  await openPanel(CHOSEN);
  await pressKeyOn(button("Other versions"));
  await settle();
  expect(document.activeElement).toBe(
    row("Preset by oratory1990 via OPRA Harman Target"),
  );
  await key("ArrowDown");
  await key("ArrowDown");
  expect(document.activeElement).toBe(row(CRINACLE));
  await key("ArrowUp");
  expect(document.activeElement).toBe(
    row("Preset by AutoEq, measured by oratory1990"),
  );
  await key("Escape");
  expect(document.activeElement).toBe(button("Other versions"));
});
