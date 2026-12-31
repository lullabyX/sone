import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, within } from "@testing-library/react";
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
const CHOSEN = {
  presets: [headphones()],
  current: outputView({ preset: "opra:hd650" }),
};
const SPEAKERS = outputView({ key: "speakers", name: "Speakers" });
let offs: (() => void)[];

beforeEach(() => {
  vi.useFakeTimers();
  mockBackend();
  vi.mocked(openUrl).mockClear();
  offs = [];
  answers.eq_load_lists = { incomplete: false };
  answers.eq_model_of = HD650;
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
const RECOMMENDED = "Preset by oratory1990 via OPRA Harman Target";
const CRINACLE = "Preset by AutoEq, measured by crinacle 711";

it("lists all versions of the headphones, with their makers", async () => {
  await openVersions();
  expect(sent).toEqual([
    ["eq_load_lists", { retry: false }],
    ["eq_model_of", { presetId: "opra:hd650" }],
  ]);
  expect(rows()).toEqual([
    `${RECOMMENDED} Recommended`,
    "Preset by AutoEq, measured by oratory1990",
    CRINACLE,
    "Preset by oratory1990 via OPRA Harman Target · 10 band graphic EQ",
  ]);
  const shown = text()!;
  expect(shown).toContain("Recommended");
  expect(shown.indexOf("Less accurate")).toBeGreaterThan(shown.indexOf("711"));
  expect(shown).toContain("Made for simpler equalizers");
});

const groups = () =>
  inPanel()
    .getAllByRole("group")
    .map((group) => [
      nameOf(group),
      [...group.querySelectorAll("[data-row]")].map(
        (r) => r.nextElementSibling!.textContent,
      ),
    ]);

it("groups them by maker, and says in each row what differs", async () => {
  await openVersions();
  expect(groups()).toEqual([
    ["Presets by oratory1990 via OPRA", ["Harman Target"]],
    [
      "Presets by AutoEq",
      ["Measured by oratory1990", "Measured by crinacle711"],
    ],
    [
      "Less accurate",
      ["Preset by oratory1990 via OPRAHarman Target · 10 band graphic EQ"],
    ],
  ]);
});

it("has the maker of the recommended version first", async () => {
  const [oratory, ...others] = HD650.model.versions;
  answers.eq_model_of = foundModel(
    "Sennheiser HD 650",
    [others[0], oratory, others[1]],
    { use: oratory.id },
  );
  await openVersions();
  expect(groups()).toEqual([
    ["Presets by oratory1990 via OPRA", ["Harman Target"]],
    [
      "Presets by AutoEq",
      ["Measured by oratory1990", "Measured by crinacle711"],
    ],
  ]);
});

const opened = () => vi.mocked(openUrl).mock.calls.map(([url]) => url);
const OPRA = "https://github.com/opra-project/OPRA";
const withoutPage = (id: string, label: string, reduced = false) => {
  const version = byOratory(id, label, reduced);
  return { ...version, credit: { ...version.credit, link: OPRA } };
};

it("links to the makers, OPRA and each preset without choosing it", async () => {
  await openVersions();
  const links = inPanel().getAllByRole("link", { name: "AutoEq" });
  expect(links).toHaveLength(1);
  await click(links[0]);
  // In the heading, and in the row that says who made it.
  const opra = inPanel().getAllByRole("link", { name: "OPRA" });
  expect(opra).toHaveLength(2);
  await click(opra[0]);
  await click(button(`Source of this preset: ${CRINACLE}`));
  // oratory1990 has a PDF for each preset.
  await click(
    button("Preset sheet (PDF): Preset by oratory1990 via OPRA Harman Target"),
  );
  expect(opened()).toEqual([
    "https://github.com/jaakkopasanen/AutoEq",
    OPRA,
    "https://example.org/crinacle",
    "https://example.org/hd650.pdf",
  ]);
  expect(sentBy("eq_pick")).toEqual([]);
});

it("says what OPRA is where its presets are listed, with its logo and a link", async () => {
  await openVersions();
  expect(inPanel().getByRole("img", { name: "OPRA" })).toBeTruthy();
  expect(text()).toContain(
    "OPRA is an open, community-run collection of headphone presets.",
  );
  await click(inPanel().getByRole("link", { name: "Learn more" }));
  expect(opened()).toEqual([OPRA]);
});

it("leaves OPRA out where no preset comes from there", async () => {
  answers.eq_model_of = foundModel("Sennheiser HD 650", [
    byAutoEq("crinacle", "crinacle • 711", "crinacle"),
    byAutoEq("oratory", "oratory1990", "oratory1990"),
  ]);
  await openVersions();
  expect(rows()).toHaveLength(2);
  expect(inPanel().queryByRole("img", { name: "OPRA" })).toBeNull();
});

it("says whose preset it is where it links to its source", async () => {
  await openVersions();
  // Only measured by oratory1990.
  await click(
    button("Source of this preset: Preset by AutoEq, measured by oratory1990"),
  );
  expect(opened()).toEqual(["https://example.org/oratory"]);
});

it("has no link to the source of a preset without a page of its own", async () => {
  answers.eq_model_of = foundModel("Sennheiser HD 650", [
    withoutPage("hd650", "Harman Target"),
    withoutPage("small", "Harman Target • 6 Band EQ", true),
  ]);
  await openVersions();
  const [main, reduced] = inPanel().getAllByRole("group");
  await click(within(main).getByRole("link", { name: "OPRA" }));
  await click(within(reduced).getByRole("link", { name: "oratory1990" }));
  await click(within(reduced).getByRole("link", { name: "OPRA" }));
  expect(opened()).toEqual([
    OPRA,
    "https://www.reddit.com/r/oratory1990/",
    OPRA,
  ]);
  // The heading has that link already.
  expect(
    inPanel().queryByRole("button", { name: /^(Source|Preset sheet)/ }),
  ).toBeNull();
});

it("tries a version on click and marks the one in use", async () => {
  const { becomes } = await openVersions();
  const inUse = () =>
    rows().filter((r) => row(r).getAttribute("aria-current") === "true");
  expect(inUse()).toEqual([`${RECOMMENDED} Recommended`]);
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

it("says in its row that a version couldn't be downloaded", async () => {
  const FAILED = "Couldn't download this preset. Your sound stays as it is.";
  answers.eq_pick = () => Promise.reject({ kind: "presetUnavailable" });
  await openVersions();
  await click(row(CRINACLE));
  await settle(60_000);
  const said = inPanel().getByText(FAILED).closest(".group")!;
  expect(said.contains(row(CRINACLE))).toBe(true);
  expect(document.querySelector(".sone-toasts")).toBeNull();
  answers.eq_pick = true;
  await click(row("Preset by AutoEq, measured by oratory1990"));
  expect(text()).not.toContain(FAILED);
});

it("says in a message what failed after the view was left", async () => {
  const late = later<boolean>();
  answers.eq_pick = late.promise;
  await openVersions();
  await click(row(CRINACLE));
  await key("Escape");
  late.reject({ kind: "presetUnavailable" });
  await settle();
  expect(document.querySelector(".sone-toasts")!.textContent).toContain(
    "Couldn't download this preset",
  );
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
      "when the view is left after the output has changed, not before",
      async (view) => {
        await view.becomes({ current: SPEAKERS });
        await settle(50);
        expect(sentBy("eq_end_trial")).toEqual([]);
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

  it("also if the output was away while comparing", async () => {
    const { becomes } = await openVersions();
    await click(row(CRINACLE));
    await becomes({ current: SPEAKERS });
    await click(row("Preset by AutoEq, measured by oratory1990"));
    await becomes({ current: outputView({ preset: "autoeq:oratory" }) });
    await click(row(CRINACLE));
    expect(sentBy("eq_pick").map(({ output }) => output)).toEqual(
      Array(3).fill("usb:dac"),
    );
    expect(sentBy("eq_end_trial")).toEqual([]);
    await key("Escape");
    await settle(50);
    expect(sentBy("eq_end_trial")).toHaveLength(1);
  });
});

it("isn't changed by an answer to a view that was left", async () => {
  const late = later<boolean>();
  answers.eq_pick = late.promise;
  const { becomes } = await openVersions();
  await click(row(CRINACLE));
  await key("Escape");
  await becomes({ current: { ...SPEAKERS, preset: "opra:hd650" } });
  await click(button("Other versions"));
  await settle();
  // Now only what the view remembers counts.
  await becomes({ current: outputView({ key: "third", name: "Third" }) });
  late.resolve(true);
  await settle();
  expect(text()).toContain("For Speakers");
  expect(row(CRINACLE).getAttribute("aria-current")).toBeNull();
});

it("says so if there is only one, and doesn't offer it again", async () => {
  answers.eq_model_of = foundModel("Sennheiser HD 650", [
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
  answers.eq_search = [
    { id: HD650.model.id, name: HD650.model.name, makers: ["oratory1990"] },
  ];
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

it("finds them by the preset, however their name is written now", async () => {
  await openVersions({
    ...CHOSEN,
    presets: [headphones({ name: "Sennheiser HD650" })],
  });
  expect(sentBy("eq_model_of")).toEqual([{ presetId: "opra:hd650" }]);
  expect(rows()).toHaveLength(4);
});

it("says when the headphones are no longer listed", async () => {
  answers.eq_model_of = () => Promise.reject({ kind: "unknownModel" });
  await openVersions();
  expect(text()).toContain("These headphones are no longer in the list");
  expect(inPanel().queryByRole("button", { name: "Try again" })).toBeNull();
});

describe("while part of the list is missing", () => {
  const PARTIAL = {
    ...foundModel("Sennheiser HD 650", [byOratory("hd650", "Harman Target")]),
    incomplete: true,
  };
  const MORE = "so there may be more versions";
  beforeEach(() => {
    answers.eq_load_lists = { incomplete: true };
    answers.eq_model_of = PARTIAL;
  });

  it("doesn't say that the headphones are gone", async () => {
    answers.eq_model_of = () => Promise.reject({ kind: "unknownModel" });
    await openVersions();
    expect(text()).not.toContain("no longer in the list");
    expect(text()).toContain("Part of the headphone list couldn't be loaded");
    answers.eq_load_lists = { incomplete: false };
    answers.eq_model_of = HD650;
    await click(button("Try again"));
    await settle();
    expect(rows()).toHaveLength(4);
  });

  it("doesn't say that there is only one version", async () => {
    await openVersions();
    expect(rows()).toHaveLength(1);
    expect(text()).not.toContain("the only version");
    expect(text()).toContain(MORE);
    // Still missing.
    await click(button("Try again"));
    await settle();
    expect(text()).toContain(MORE);
    answers.eq_load_lists = { incomplete: false };
    answers.eq_model_of = HD650;
    await click(button("Try again"));
    await settle();
    expect(sentBy("eq_load_lists").map(({ retry }) => retry)).toEqual([
      false,
      true,
      true,
    ]);
    expect(rows()).toHaveLength(4);
    expect(text()).not.toContain(MORE);
  });

  it("looks again the next time", async () => {
    await openVersions();
    await key("Escape");
    answers.eq_load_lists = { incomplete: false };
    answers.eq_model_of = HD650;
    await click(button("Other versions"));
    await settle();
    expect(rows()).toHaveLength(4);
    expect(text()).not.toContain(MORE);
  });

  it("also looks again after choosing headphones", async () => {
    answers.eq_search = [
      { id: HD650.model.id, name: HD650.model.name, makers: ["oratory1990"] },
    ];
    answers.eq_model = PARTIAL;
    answers.eq_model_of = HD650;
    const { becomes } = await openPanel();
    await click(button(/^Choose/));
    await type(searchBox(), "hd");
    await click(option("Sennheiser HD 650"));
    await becomes(CHOSEN);
    await click(button("Other versions"));
    await settle();
    expect(rows()).toHaveLength(4);
  });
});

it.each<[string, () => void]>([
  [
    "nothing could be loaded",
    () =>
      (answers.eq_load_lists = () =>
        Promise.reject({ kind: "listsUnavailable" })),
  ],
  [
    "part is missing",
    () => (answers.eq_model_of = { ...HD650, incomplete: true }),
  ],
])('keeps the focus on "Try again" if %s', async (_, fail) => {
  fail();
  await openPanel(CHOSEN);
  await pressKeyOn(button("Other versions"));
  await settle();
  const again = answers.eq_load_lists;
  const lists = later<object>();
  answers.eq_load_lists = lists.promise;
  await pressKeyOn(button("Try again"));
  expect(document.activeElement).toBe(button("Try again"));
  await pressKeyOn(button("Try again"));
  expect(sentBy("eq_load_lists")).toHaveLength(2);
  if (typeof again === "function") lists.reject({ kind: "listsUnavailable" });
  else lists.resolve(again as object);
  await settle();
  expect(document.activeElement).toBe(button("Try again"));

  answers.eq_load_lists = { incomplete: false };
  answers.eq_model_of = HD650;
  await pressKeyOn(button("Try again"));
  await settle();
  expect(document.activeElement).toBe(row(`${RECOMMENDED} Recommended`));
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
  expect(document.activeElement).toBe(row(`${RECOMMENDED} Recommended`));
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
