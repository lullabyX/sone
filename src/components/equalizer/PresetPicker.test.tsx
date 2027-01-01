import {
  afterEach,
  beforeEach,
  describe,
  expect,
  it,
  onTestFinished,
  vi,
} from "vitest";
import { act, cleanup, fireEvent, screen } from "@testing-library/react";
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

import type { EqState, ModelHit } from "../../api/equalizer";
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
  type Later,
  nameOf,
  mockBackend,
  openPanel,
  option,
  options,
  panel,
  playPause,
  pressKeyOn,
  searchBox,
  sent,
  sentBy,
  settle,
  type,
} from "./testPanel";
import { headphones, outputView, ownPreset } from "./testState";

const HD650 = foundModel("Sennheiser HD 650", [
  byOratory("hd650", "Harman Target"),
  byAutoEq("hd650", "crinacle • GRAS 43AG-7", "crinacle"),
]);
const SUNDARA = foundModel(
  "HIFIMAN Sundara",
  [
    byOratory("new", "Harman Target • 2020 revised earpads"),
    byOratory("old", "Harman Target • pre 2020 earpad revision"),
    byAutoEq("sundara", "crinacle • GRAS 43AG-7", "crinacle"),
  ],
  {
    ask: {
      options: [
        byOratory("new", "Harman Target • 2020 revised earpads"),
        byOratory("old", "Harman Target • pre 2020 earpad revision"),
      ],
      notSure: "autoeq:sundara",
    },
  },
);
const hit = ({ model: { id, name, versions } }: typeof HD650): ModelHit => ({
  id,
  name,
  makers: [...new Set(versions.map((v) => v.credit.maker))],
});

beforeEach(() => {
  vi.useFakeTimers();
  mockBackend();
  vi.mocked(openUrl).mockClear();
  answers.eq_load_lists = { incomplete: false };
  answers.eq_search = [hit(HD650), hit(SUNDARA)];
  answers.eq_model = ({ modelId }: { modelId?: string }) =>
    [HD650, SUNDARA].find((m) => m.model.id === modelId);
  answers.eq_pick = true;
  answers.eq_use_preset = 7;
  answers.eq_remove = 8;
  answers.eq_undo = true;
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

const OWN = ownPreset({ taste: [3, 0, 0, 0, 0] });
/** With two presets, the headphones in use. */
const CHOSEN: Partial<EqState> = {
  presets: [headphones(), OWN],
  current: outputView({ preset: "opra:hd650" }),
};

async function openChange(over: Partial<EqState> = CHOSEN) {
  const view = await openPanel(over);
  await click(button(/^(Change$|Choose )/));
  return view;
}
const text = () => panel()!.textContent;
const isMain = () => inPanel().queryAllByRole("slider").length === 5;
const isAlert = (message: string) => screen.queryByText(message) !== null;
const FAILED = "Couldn't download this preset. Your sound stays as it is.";
const toasts = () => document.querySelector(".sone-toasts");
/** The rows that say so. */
const failedRows = () =>
  inPanel()
    .queryAllByText(FAILED)
    .map((el) => nameOf(el.closest(".group")!.querySelector("[data-row]")!));

describe("with an empty search", () => {
  it("shows what there is and asks for nothing", async () => {
    await openChange();
    expect(options()).toEqual([
      "No preset",
      "Sennheiser HD 650",
      "Late nights",
    ]);
    expect(text()).toContain("Your presets");
    expect(sent).toEqual([]);
  });

  it("helps on first use", async () => {
    await openChange({});
    expect(text()).toContain("Choose your headphones");
    expect(options()).toEqual(["No preset"]);
    expect(text()).not.toContain("Your presets");
    expect(text()).toContain("Which headphones do you have?");
  });

  it("marks the preset in use, not only by colour", async () => {
    await openChange();
    const inUse = () =>
      options().filter(
        (name) => option(name).getAttribute("aria-selected") === "true",
      );
    expect(inUse()).toEqual(["Sennheiser HD 650"]);
    expect(inPanel().getAllByRole("img", { name: "In use" })).toHaveLength(1);
    cleanup();
    await openChange({ presets: [OWN] });
    expect(inUse()).toEqual(["No preset"]);
  });

  it("leaves out presets that are only being tried", async () => {
    await openChange({ presets: [headphones({ trial: true }), OWN] });
    expect(options()).toEqual(["No preset", "Late nights"]);
  });

  it("tells two versions of the same headphones apart", async () => {
    const credit = {
      maker: "AutoEq",
      measuredBy: "crinacle",
      link: "https://example.org",
      viaOpra: false,
    };
    await openChange({
      presets: [
        headphones({ bands: [] }),
        headphones({ id: "2", version: "crinacle • 711", credit }),
      ],
    });
    expect(text()).toContain("Preset by oratory1990");
    expect(text()).toContain("Edited by you");
    expect(text()).toContain("711 · Preset by AutoEq, measured by crinacle");
  });

  it("gives the credit a line of its own, and one kind of dot between the parts", async () => {
    await openChange({
      presets: [
        headphones({ bands: [], version: "Harman Target • velour earpads" }),
      ],
    });
    const lines = [
      ...inPanel()
        .getByText(/^Edited by you/)
        .parentElement!.querySelectorAll(":scope > span"),
    ];
    expect(lines.map((l) => [l.className, l.textContent])).toEqual([
      ["block", "Edited by you · Harman Target · velour earpads"],
      ["block", " · Preset by oratory1990 via OPRA"],
    ]);
    // Seen: the dot before the credit is only read out.
    expect(lines[1].firstElementChild!.className).toBe("sr-only");
  });
});

describe("a preset of yours", () => {
  it("is used, with Undo as it moves the dots", async () => {
    await openChange();
    await click(option("Late nights"));
    expect(sentBy("eq_use_preset")).toEqual([
      { output: "usb:dac", id: "own:1" },
    ]);
    expect(isMain()).toBe(true);
    expect(isAlert("The dots are back where you saved them")).toBe(true);
    await click(screen.getByRole("button", { name: "Undo" }));
    expect(sentBy("eq_undo")).toEqual([{ token: 7 }]);
  });

  it("needs no Undo if the dots stay where they are", async () => {
    await openChange({
      ...CHOSEN,
      current: outputView({ preset: "opra:hd650", taste: [3, 0, 0, 0, 0] }),
    });
    await click(option("Late nights"));
    expect(isMain()).toBe(true);
    expect(screen.queryByRole("button", { name: "Undo" })).toBeNull();
    cleanup();
    await openChange({
      ...CHOSEN,
      current: outputView({ preset: "own:1", taste: [3, 0, 0, 0, 0] }),
    });
    await click(option("Sennheiser HD 650"));
    expect(screen.queryByRole("button", { name: "Undo" })).toBeNull();
  });

  it("is switched on if it is in use, with the dots as they are", async () => {
    await openChange({
      ...CHOSEN,
      current: outputView({
        on: false,
        preset: "own:1",
        taste: [0, 2, 0, 0, 0],
        tasteMoved: true,
      }),
    });
    await click(option("Late nights"));
    expect(sentBy("eq_resume_preset")).toEqual([
      { output: "usb:dac", id: "own:1" },
    ]);
    expect(sentBy("eq_use_preset")).toEqual([]);
    expect(isMain()).toBe(true);
    expect(screen.queryByRole("button", { name: "Undo" })).toBeNull();
  });

  it("centres the dots when left for no preset", async () => {
    await openChange({
      ...CHOSEN,
      current: outputView({ preset: "own:1", taste: [3, 0, 0, 0, 0] }),
    });
    await click(option("No preset"));
    expect(sentBy("eq_use_preset")).toEqual([{ output: "usb:dac", id: null }]);
    expect(isAlert("The dots are centered again")).toBe(true);
  });

  it("stays when it can't be used", async () => {
    answers.eq_use_preset = () => Promise.reject({ kind: "unknownPreset" });
    await openChange();
    await click(option("Late nights"));
    expect(isMain()).toBe(false);
    expect(isAlert("This preset no longer exists")).toBe(true);
  });

  it("isn't pointed at by the search box while it is renamed", async () => {
    await openChange();
    const box = searchBox();
    const pointed = () => {
      const id = box.getAttribute("aria-activedescendant");
      return id && nameOf(document.getElementById(id)!);
    };
    let before: string | null = null;
    while (pointed() !== "Late nights") {
      before = pointed();
      await key("ArrowDown");
    }
    await click(button("Rename Late nights"));
    expect(pointed()).toBeNull();
    await act(async () => void fireEvent.keyDown(box, { key: "Enter" }));
    expect(sentBy("eq_use_preset")).toEqual([]);
    await click(button("Cancel"));
    expect(pointed()).toBe("Late nights");
    // The arrows go on from there meanwhile.
    await click(button("Rename Late nights"));
    await act(async () => void fireEvent.keyDown(box, { key: "ArrowUp" }));
    expect(before).not.toBeNull();
    expect(pointed()).toBe(before);
  });

  it("is renamed in place, headphones aren't", async () => {
    await openChange();
    expect(
      inPanel().queryByRole("button", { name: "Rename Sennheiser HD 650" }),
    ).toBeNull();
    await click(button("Rename Late nights"));
    const field = inPanel().getByRole<HTMLInputElement>("textbox");
    expect(field.value).toBe("Late nights");
    expect(document.activeElement).toBe(field);
    await type(field, "Mornings");
    await click(button("Save"));
    expect(sentBy("eq_rename")).toEqual([{ id: "own:1", name: "Mornings" }]);
    expect(inPanel().queryByRole("textbox")).toBeNull();
  });

  it("keeps its name after Escape and when it wasn't changed", async () => {
    await openChange();
    await click(button("Rename Late nights"));
    await type(inPanel().getByRole("textbox"), "Mornings");
    await key("Escape");
    expect(inPanel().queryByRole("textbox")).toBeNull();
    expect(option("Late nights")).toBeTruthy();
    await click(button("Rename Late nights"));
    await click(button("Save"));
    expect(inPanel().queryByRole("textbox")).toBeNull();
    expect(sent).toEqual([]);
  });

  it("isn't being renamed any more after a search", async () => {
    await openChange();
    await click(button("Rename Late nights"));
    await click(searchBox());
    await type(searchBox(), "h");
    await type(searchBox(), "");
    expect(option("Late nights")).toBeTruthy();
    expect(inPanel().queryByRole("textbox")).toBeNull();
    expect(document.activeElement).toBe(searchBox());
  });

  describe("renamed after another", () => {
    const TWO = {
      ...CHOSEN,
      presets: [OWN, ownPreset({ id: "own:2", name: "Mornings" })],
    };
    const field = () => inPanel().getByRole<HTMLInputElement>("textbox");

    it.each([
      ["Late nights", "Mornings"],
      ["Mornings", "Late nights"],
    ])("has the cursor: first %s, then %s", async (first, second) => {
      await openChange(TWO);
      await pressKeyOn(button(`Rename ${first}`));
      await pressKeyOn(button(`Rename ${second}`));
      expect(field().value).toBe(second);
      expect(document.activeElement).toBe(field());
      await key("Escape");
      expect(document.activeElement).toBe(button(`Rename ${second}`));
    });

    it("stays open when the first name is saved late", async () => {
      const saved = later<null>();
      answers.eq_rename = saved.promise;
      await openChange(TWO);
      await click(button("Rename Late nights"));
      await type(field(), "Evenings");
      await click(button("Save"));
      await click(button("Rename Mornings"));
      saved.resolve(null);
      await settle();
      expect(field().value).toBe("Mornings");
    });
  });

  it("can be removed, with Undo, and so can headphones", async () => {
    await openChange();
    await click(button("Remove Late nights"));
    await click(button("Remove Sennheiser HD 650"));
    expect(sentBy("eq_remove")).toEqual([
      { id: "own:1" },
      { id: "opra:hd650" },
    ]);
    expect(isMain()).toBe(false);
    // Only the newest removal can be undone.
    expect(isAlert('Removed "Late nights"')).toBe(false);
    expect(isAlert('Removed "Sennheiser HD 650"')).toBe(true);
    await click(screen.getByRole("button", { name: "Undo" }));
    expect(sentBy("eq_undo")).toEqual([{ token: 8 }]);
  });

  it("goes alone when its bin is double-clicked", async () => {
    await openChange();
    await click(button("Remove Late nights"));
    // The next row has moved up.
    await click(button("Remove Sennheiser HD 650"), 2);
    expect(sentBy("eq_remove")).toEqual([{ id: "own:1" }]);
    // Only one removal can be undone.
    await click(button("Remove Sennheiser HD 650"), 3);
    expect(sentBy("eq_remove")).toHaveLength(1);
    await click(button("Remove Sennheiser HD 650"));
    expect(sentBy("eq_remove")).toHaveLength(2);
  });

  it("stays open for its new name when the pencil is double-clicked", async () => {
    await openChange();
    await click(button("Rename Late nights"));
    await click(button("Cancel"), 2);
    await click(button("Save"), 2);
    const field = inPanel().getByRole("textbox");
    // Between them.
    await click(field.closest("form")!, 2);
    expect(document.activeElement).toBe(field);
    await pressKeyOn(button("Cancel"));
    expect(inPanel().queryByRole("textbox")).toBeNull();
  });
});

it("opens with a double click without picking the row under it", async () => {
  await openChange();
  await click(option("No preset"), 2);
  expect(sent).toEqual([]);
  expect(isMain()).toBe(false);
  await pressKeyOn(option("No preset"));
  expect(sentBy("eq_use_preset")).toHaveLength(1);
});

it("says which one of the same name a button removes", async () => {
  const [, crinacle] = HD650.model.versions;
  await openChange({
    presets: [
      headphones(),
      headphones({
        id: crinacle.id,
        version: crinacle.label,
        credit: crinacle.credit,
      }),
      OWN,
    ],
  });
  const names = inPanel()
    .getAllByRole("button", { name: /^Remove/ })
    .map((b) => b.getAttribute("aria-label"));
  expect(names).toEqual([
    "Remove Sennheiser HD 650, Harman Target · Preset by oratory1990 via OPRA",
    expect.stringMatching(
      /^Remove Sennheiser HD 650, .*Preset by AutoEq, measured by crinacle$/,
    ),
    "Remove Late nights",
  ]);
});

describe("many presets", () => {
  const scrolled = vi.fn();
  beforeEach(() => {
    scrolled.mockClear();
    Element.prototype.scrollIntoView = function (this: Element) {
      scrolled(nameOf(this));
    };
  });
  afterEach(() => {
    Reflect.deleteProperty(Element.prototype, "scrollIntoView");
  });
  const presets = Array.from({ length: 30 }, (_, i) =>
    ownPreset({ id: `own:${i}`, name: `Mine ${i}` }),
  );

  it("show the one in use when they are opened", async () => {
    await openChange({ presets, current: outputView({ preset: "own:17" }) });
    expect(scrolled.mock.calls).toEqual([["Mine 17"]]);
    expect(document.activeElement).toBe(searchBox());
  });

  it("show it again after a search", async () => {
    await openChange({ presets, current: outputView({ preset: "own:17" }) });
    await type(searchBox(), "h");
    scrolled.mockClear();
    await type(searchBox(), "");
    expect(scrolled.mock.calls).toEqual([["Mine 17"]]);
  });

  it("show the row that Enter picks after a search", async () => {
    await openChange({ presets, current: outputView({ preset: "own:17" }) });
    for (let i = 0; i < 3; i++) await key("ArrowDown");
    const row = document.getElementById(
      searchBox().getAttribute("aria-activedescendant")!,
    )!;
    const name = nameOf(row);
    expect(name).not.toBe("Mine 17");
    await type(searchBox(), "h");
    await type(searchBox(), "");
    expect(scrolled.mock.lastCall).toEqual([name]);
    expect(
      nameOf(
        document.getElementById(
          searchBox().getAttribute("aria-activedescendant")!,
        )!,
      ),
    ).toBe(name);
  });

  it("stay where they are when something changes later", async () => {
    const { becomes } = await openChange({
      presets,
      current: outputView({ preset: "own:17" }),
    });
    scrolled.mockClear();
    await becomes({ presets: presets.slice(1) });
    expect(scrolled).not.toHaveBeenCalled();
  });
});

describe("the list of headphones", () => {
  it("says who made the presets of each, apart from its name", async () => {
    answers.eq_search = [hit(HD650), { ...hit(SUNDARA), makers: ["AutoEq"] }];
    await openChange();
    await type(searchBox(), "s");
    const said = (name: string) =>
      document.getElementById(option(name).getAttribute("aria-describedby")!)!
        .textContent;
    expect(options()).toEqual(["Sennheiser HD 650", "HIFIMAN Sundara"]);
    expect(said("Sennheiser HD 650")).toBe("oratory1990 · AutoEq");
    expect(said("HIFIMAN Sundara")).toBe("AutoEq");
  });

  it("is loaded once, with the first letter", async () => {
    await openChange();
    await type(searchBox(), " ");
    expect(sent).toEqual([]);
    for (const query of ["h", "hd", "", "s"]) await type(searchBox(), query);
    expect(sentBy("eq_load_lists")).toHaveLength(1);
    expect(sentBy("eq_search").slice(-1)).toEqual([{ query: "s" }]);
    expect(options()).toEqual(["Sennheiser HD 650", "HIFIMAN Sundara"]);
  });

  it("leaves the rest usable while it loads, then finds what is typed by then", async () => {
    const lists = later<object>();
    answers.eq_load_lists = lists.promise;
    await openChange();
    await type(searchBox(), "h");
    expect(text()).toContain("Loading the headphone list…");
    await type(searchBox(), "");
    expect(options()).toContain("Late nights");
    await type(searchBox(), "hd");
    expect(sentBy("eq_search")).toEqual([]);
    lists.resolve({ incomplete: false });
    await settle();
    expect(sentBy("eq_search")).toEqual([{ query: "hd" }]);
    expect(options()).toHaveLength(2);
  });

  it("never shows results for an older text", async () => {
    const slow = later<ModelHit[]>();
    answers.eq_search = ({ query }: { query?: string }) =>
      query === "h" ? slow.promise : [hit(SUNDARA)];
    await openChange();
    await type(searchBox(), "h");
    await type(searchBox(), "hi");
    expect(options()).toEqual(["HIFIMAN Sundara"]);
    slow.resolve([hit(HD650)]);
    await settle();
    expect(options()).toEqual(["HIFIMAN Sundara"]);
    await type(searchBox(), "");
    expect(options()[0]).toBe("No preset");
  });

  it("says when it can't be loaded, and tries again only when asked", async () => {
    answers.eq_load_lists = () => Promise.reject({ kind: "listsUnavailable" });
    await openChange();
    await type(searchBox(), "h");
    await type(searchBox(), "hd");
    expect(text()).toContain("Couldn't load the headphone list");
    expect(sentBy("eq_load_lists")).toHaveLength(1);
    answers.eq_load_lists = { incomplete: false };
    await click(button("Try again"));
    expect(sentBy("eq_load_lists")).toHaveLength(2);
    expect(sentBy("eq_load_lists")).toEqual([
      { retry: false },
      { retry: true },
    ]);
    expect(options()).toHaveLength(2);
    expect(document.activeElement).toBe(searchBox());
    expect(sentBy("eq_search")).toEqual([{ query: "hd" }]);
  });

  it("shows a general message for an unknown error", async () => {
    answers.eq_search = () => Promise.reject("invalid args `query`");
    await openChange();
    await type(searchBox(), "h");
    expect(text()).toContain("An unexpected error occurred");
    expect(text()).not.toContain("invalid args");
  });
});

describe("nothing found", () => {
  beforeEach(() => void (answers.eq_search = []));

  it("offers to shape the sound, which takes the correction away", async () => {
    await openChange();
    await type(searchBox(), "  <img src=x> ");
    expect(text()).toContain('No match for "<img src=x>"');
    await click(button("Shape it myself"));
    expect(sentBy("eq_use_preset")).toEqual([{ output: "usb:dac", id: null }]);
    expect(isMain()).toBe(true);
  });

  it.each([
    ["letters", "a".repeat(5000), "a".repeat(60) + "…"],
    ["whole characters", "👩‍👩‍👧é".repeat(40), "👩‍👩‍👧é".repeat(30) + "…"],
    ["words", "ab ".repeat(40), "ab ".repeat(20).trim() + "…"],
    ["nothing of a short one", "b".repeat(60), "b".repeat(60)],
  ])("shortens a long text by %s", async (_, query, shown) => {
    await openChange();
    await type(searchBox(), query);
    expect(isAlert(`No match for "${shown}"`)).toBe(true);
    expect(sentBy("eq_search").slice(-1)).toEqual([{ query: query.trim() }]);
  });

  it("shortens by code points where the web view can't tell characters", async () => {
    const { Segmenter } = Intl;
    Reflect.deleteProperty(Intl, "Segmenter");
    onTestFinished(() => void Object.assign(Intl, { Segmenter }));
    await openChange();
    await type(searchBox(), "😀".repeat(61));
    expect(isAlert(`No match for "${"😀".repeat(60)}…"`)).toBe(true);
  });

  it("offers to paste a preset", async () => {
    await openChange();
    await type(searchBox(), "x");
    await click(button("Paste a preset"));
    expect(
      inPanel().getByRole("textbox", { name: "Preset text" }),
    ).toBeTruthy();
    await key("Escape");
    expect((searchBox() as HTMLInputElement).value).toBe("x");
  });
});

describe("part of the list missing", () => {
  const TITLE = "Part of the headphone list couldn't be loaded";
  const hits = [
    { id: "hd650", name: "Sennheiser HD 650", makers: ["oratory1990"] },
  ];
  beforeEach(() => {
    answers.eq_load_lists = { incomplete: true };
    answers.eq_search = [];
  });

  it("says so instead of that nothing matches, with the same ways on", async () => {
    await openChange();
    await type(searchBox(), "x");
    expect(text()).toContain(TITLE);
    expect(text()).not.toContain("No match");
    await click(button("Paste a preset"));
    await key("Escape");
    await click(button("Shape it myself"));
    expect(sentBy("eq_use_preset")).toEqual([{ output: "usb:dac", id: null }]);
    expect(sentBy("eq_load_lists")).toEqual([{ retry: false }]);
  });

  it("is no topic while something is found", async () => {
    answers.eq_search = hits;
    await openChange();
    await type(searchBox(), "hd");
    expect(options()).toHaveLength(1);
    expect(text()).not.toContain(TITLE);
    expect(inPanel().queryByRole("button", { name: "Try again" })).toBeNull();
  });

  it("asks again when asked, and shows what was missing", async () => {
    await openChange();
    await type(searchBox(), "hd");
    const lists = later<object>();
    answers.eq_load_lists = lists.promise;
    await click(button("Try again"));
    expect(sentBy("eq_load_lists")).toEqual([
      { retry: false },
      { retry: true },
    ]);
    expect(text()).toContain("Loading the headphone list");
    expect(text()).not.toContain(TITLE);
    expect(document.activeElement).toBe(searchBox());
    answers.eq_search = hits;
    lists.resolve({ incomplete: false });
    await settle();
    expect(options()).toHaveLength(1);
    answers.eq_search = [];
    await type(searchBox(), "x");
    expect(text()).toContain('No match for "x"');
  });

  it("keeps searching what is there meanwhile", async () => {
    await openChange();
    await type(searchBox(), "x");
    const lists = later<object>();
    answers.eq_load_lists = lists.promise;
    await click(button("Try again"));
    answers.eq_search = hits;
    await type(searchBox(), "hd");
    expect(options()).toHaveLength(1);
    lists.resolve({ incomplete: true });
    await settle();
    expect(options()).toHaveLength(1);
    answers.eq_search = [];
    await type(searchBox(), "x");
    expect(text()).toContain(TITLE);
  });
});

describe("a model", () => {
  const search = async (over = CHOSEN) => {
    const view = await openChange(over);
    await type(searchBox(), "h");
    return view;
  };

  it("is used at once and leads back", async () => {
    await search();
    await click(option("Sennheiser HD 650"));
    expect(sentBy("eq_pick")).toEqual([
      { output: "usb:dac", versionId: "opra:hd650", trial: false },
    ]);
    expect(isMain()).toBe(true);
  });

  it("shows its download, and a failed one leaves everything as it was", async () => {
    const download = later<boolean>();
    answers.eq_pick = download.promise;
    await search();
    await click(option("Sennheiser HD 650"));
    expect(option("Sennheiser HD 650").getAttribute("aria-busy")).toBe("true");
    expect(isMain()).toBe(false);
    download.reject({ kind: "presetUnavailable" });
    await settle();
    expect(option("Sennheiser HD 650").getAttribute("aria-busy")).toBe("false");
    expect(isMain()).toBe(false);
    expect(failedRows()).toEqual(["Sennheiser HD 650"]);
  });

  describe("that couldn't be downloaded", () => {
    const fail = async (meanwhile = async () => {}) => {
      const download = later<boolean>();
      answers.eq_pick = download.promise;
      await search();
      await click(option("Sennheiser HD 650"));
      await meanwhile();
      download.reject({ kind: "presetUnavailable" });
      await settle();
    };

    it("says so in its row, and nowhere else, until something is done", async () => {
      await fail();
      await settle(60_000);
      expect(failedRows()).toEqual(["Sennheiser HD 650"]);
      expect(toasts()).toBeNull();
      const row = option("Sennheiser HD 650");
      const described = row.getAttribute("aria-describedby")!.split(" ");
      expect(
        described.map((id) => document.getElementById(id)!.textContent),
      ).toEqual(["oratory1990 · AutoEq", FAILED]);
    });

    it.each<[string, () => Promise<unknown>]>([
      [
        "is clicked again",
        () => {
          answers.eq_pick = later<boolean>().promise;
          return click(option("Sennheiser HD 650"));
        },
      ],
      ["another is clicked", () => click(option("HIFIMAN Sundara"))],
      ["something is typed", () => type(searchBox(), "hd")],
      [
        "the view was left",
        async () => {
          await key("Escape");
          await click(button("Change"));
          await type(searchBox(), "h");
        },
      ],
    ])("doesn't say so any more once %s", async (_, act) => {
      await fail();
      await act();
      expect(text()).not.toContain(FAILED);
      expect(toasts()).toBeNull();
    });

    it("says so in its row after more was typed, if it is still there", async () => {
      await fail(() => type(searchBox(), "hd"));
      expect(failedRows()).toEqual(["Sennheiser HD 650"]);
      expect(toasts()).toBeNull();
    });

    it("says so in a message once its row is gone", async () => {
      await fail(async () => {
        answers.eq_search = [hit(SUNDARA)];
        await type(searchBox(), "sundara");
      });
      expect(failedRows()).toEqual([]);
      expect(isAlert(FAILED)).toBe(true);
    });

    it("says so in a message while its row is about to go", async () => {
      const results = later<ModelHit[]>();
      await fail(async () => {
        answers.eq_search = results.promise;
        await type(searchBox(), "sundara");
      });
      expect(option("Sennheiser HD 650")).toBeTruthy();
      expect(failedRows()).toEqual([]);
      expect(isAlert(FAILED)).toBe(true);
      results.resolve([hit(SUNDARA)]);
      await settle();
      expect(failedRows()).toEqual([]);
      expect(screen.getAllByText(FAILED)).toHaveLength(1);
    });

    it("says so beside the answer that was clicked", async () => {
      answers.eq_pick = () => Promise.reject({ kind: "presetUnavailable" });
      await search();
      await click(option("HIFIMAN Sundara"));
      await click(button(/^Not sure/));
      expect(failedRows()).toEqual(["Not sure"]);
      expect(toasts()).toBeNull();
    });
  });

  it("says in its row when it isn't listed any more", async () => {
    answers.eq_model = () => Promise.reject({ kind: "unknownModel" });
    await search();
    await click(option("HIFIMAN Sundara"));
    expect(text()).toContain("These headphones are no longer in the list");
    expect(toasts()).toBeNull();
  });

  it.each([
    ["is replaced", (d: Later<boolean>) => d.resolve(false)],
    ["fails", (d: Later<boolean>) => d.reject({ kind: "presetUnavailable" })],
  ])("gives way to a newer click, also when it %s", async (_, end) => {
    const older = later<boolean>();
    const newer = later<boolean>();
    answers.eq_pick = ({ versionId }: { versionId?: string }) =>
      versionId === "opra:hd650" ? older.promise : newer.promise;
    answers.eq_model = ({ modelId }: { modelId?: string }) =>
      modelId === HD650.model.id
        ? HD650
        : { ...SUNDARA, choice: { use: "autoeq:sundara" } };
    await search();
    await click(option("Sennheiser HD 650"));
    await click(option("HIFIMAN Sundara"));
    await settle(30);
    expect(sentBy("eq_pick")).toHaveLength(2);
    end(older);
    await settle();
    expect(option("HIFIMAN Sundara").getAttribute("aria-busy")).toBe("true");
    expect(option("Sennheiser HD 650").getAttribute("aria-busy")).toBe("false");
    expect(document.querySelector(".sone-toasts")).toBeNull();
    newer.resolve(true);
    await settle();
    expect(isMain()).toBe(true);
  });

  it("clicked before something else isn't used after all", async () => {
    const model = later<typeof HD650>();
    answers.eq_model = model.promise;
    await search();
    await click(option("Sennheiser HD 650"));
    await type(searchBox(), "");
    await click(option("Late nights"));
    model.resolve(HD650);
    await settle();
    expect(sentBy("eq_pick")).toEqual([]);
  });

  it("still arrives after leaving, without opening anything", async () => {
    const download = later<boolean>();
    answers.eq_pick = download.promise;
    await search();
    await click(option("Sennheiser HD 650"));
    await key("Escape");
    await key("Escape");
    expect(panel()).toBeNull();
    download.reject({ kind: "presetUnavailable" });
    await settle();
    expect(isAlert(FAILED)).toBe(true);
    expect(panel()).toBeNull();
  });

  it("doesn't pull anyone out of another view when it arrives", async () => {
    const model = later<object>();
    answers.eq_model = model.promise;
    await openChange();
    await type(searchBox(), "sundara");
    await click(option("HIFIMAN Sundara"));
    await click(button("Paste a preset"));
    model.resolve(SUNDARA);
    await settle();
    expect(inPanel().queryByLabelText("Preset text")).not.toBeNull();
  });

  it.each<[string, () => Promise<unknown>]>([
    ["an older text", () => type(searchBox(), "sundara")],
    [
      "a search opened since",
      async () => {
        await key("Escape");
        await click(button("Change"));
        await type(searchBox(), "h");
      },
    ],
  ])("closes nothing if the click belonged to %s", async (_, goOn) => {
    const download = later<boolean>();
    answers.eq_pick = download.promise;
    await search();
    await click(option("Sennheiser HD 650"));
    await goOn();
    const typed = (searchBox() as HTMLInputElement).value;
    download.resolve(true);
    await settle();
    expect(isMain()).toBe(false);
    expect((searchBox() as HTMLInputElement).value).toBe(typed);
  });

  it("asks nothing any more after another text was typed", async () => {
    const model = later<object>();
    answers.eq_model = model.promise;
    await search();
    await click(option("HIFIMAN Sundara"));
    await type(searchBox(), "hd");
    model.resolve(SUNDARA);
    await settle();
    expect(text()).not.toContain("Which version do you have?");
    expect((searchBox() as HTMLInputElement).value).toBe("hd");
  });

  it("is downloaded once, however often it is clicked", async () => {
    const download = later<boolean>();
    answers.eq_pick = download.promise;
    await search();
    for (let i = 0; i < 3; i++) await click(option("Sennheiser HD 650"));
    expect(sentBy("eq_model")).toHaveLength(1);
    expect(sentBy("eq_pick")).toHaveLength(1);
    // Clicked again in a new search, it leads back from there.
    await key("Escape");
    await click(button("Change"));
    await type(searchBox(), "h");
    expect(option("Sennheiser HD 650").getAttribute("aria-busy")).toBe("true");
    await click(option("Sennheiser HD 650"));
    expect(sentBy("eq_pick")).toHaveLength(1);
    download.resolve(true);
    await settle();
    expect(isMain()).toBe(true);
  });

  it("is picked anew after a version was tried meanwhile", async () => {
    const first = later<boolean>();
    answers.eq_pick = first.promise;
    answers.eq_model_of = HD650;
    await search();
    await click(option("Sennheiser HD 650"));
    await key("Escape");
    await click(button("Other versions"));
    await settle();
    answers.eq_pick = true;
    await click(button(/^Preset by AutoEq, measured by crinacle/));
    await key("Escape");
    await click(button("Change"));
    await type(searchBox(), "h");
    await settle(30);
    expect(option("Sennheiser HD 650").getAttribute("aria-busy")).toBe("true");
    await click(option("Sennheiser HD 650"));
    await settle(30);
    expect(sentBy("eq_pick").map(({ versionId }) => versionId)).toEqual([
      "opra:hd650",
      "autoeq:hd650",
      "opra:hd650",
    ]);
    expect(isMain()).toBe(true);
    first.resolve(false);
    await settle(30);
    expect(sentBy("eq_pick")).toHaveLength(3);
  });

  describe("dropped by the backend", () => {
    const drop = async (clicks: number, meanwhile = async () => {}) => {
      const picks = [later<boolean>(), later<boolean>()];
      answers.eq_pick = () => picks[sentBy("eq_pick").length - 1].promise;
      await search();
      for (let i = 0; i < clicks; i++) await click(option("Sennheiser HD 650"));
      await meanwhile();
      picks[0].resolve(false);
      await settle(30);
      return picks[1];
    };
    const isBusy = () =>
      option("Sennheiser HD 650").getAttribute("aria-busy") === "true";

    it("is picked once more if it was clicked again", async () => {
      const second = await drop(3);
      expect(sentBy("eq_pick")).toHaveLength(2);
      expect(isBusy()).toBe(true);
      second.resolve(true);
      await settle(30);
      expect(isMain()).toBe(true);
    });

    it("isn't picked a third time", async () => {
      const second = await drop(2);
      second.resolve(false);
      await settle(30);
      expect(sentBy("eq_pick")).toHaveLength(2);
      expect(isBusy()).toBe(false);
    });

    it("stays dropped if it was clicked only once", async () => {
      await drop(1);
      expect(sentBy("eq_pick")).toHaveLength(1);
      expect(isBusy()).toBe(false);
    });

    it("stays dropped if something else was chosen after the clicks", async () => {
      await drop(2, async () => {
        await type(searchBox(), "");
        await click(button("Remove Late nights"));
      });
      expect(sentBy("eq_pick")).toHaveLength(1);
    });
  });

  it("isn't downloaded again by itself when that failed", async () => {
    const download = later<boolean>();
    answers.eq_pick = download.promise;
    await search();
    for (let i = 0; i < 2; i++) await click(option("Sennheiser HD 650"));
    download.reject({ kind: "presetUnavailable" });
    await settle(30);
    expect(sentBy("eq_pick")).toHaveLength(1);
  });

  it("can be tried again after it failed", async () => {
    answers.eq_pick = () => Promise.reject({ kind: "presetUnavailable" });
    await search();
    await click(option("Sennheiser HD 650"));
    await click(option("Sennheiser HD 650"));
    expect(sentBy("eq_pick")).toHaveLength(2);
  });

  it("is downloaded for each output it is chosen for", async () => {
    answers.eq_pick = later<boolean>().promise;
    const { becomes } = await search();
    await click(option("Sennheiser HD 650"));
    await key("Escape");
    await becomes({
      current: outputView({ key: "speakers", name: "Speakers" }),
    });
    await click(button("Choose a preset"));
    await type(searchBox(), "h");
    await click(option("Sennheiser HD 650"));
    await settle(30);
    expect(sentBy("eq_pick").map(({ output }) => output)).toEqual([
      "usb:dac",
      "speakers",
    ]);
  });

  it("asks which version it is, in plain words", async () => {
    await search();
    await click(option("HIFIMAN Sundara"));
    expect(sentBy("eq_pick")).toEqual([]);
    expect(text()).toContain("Which version do you have?");
    expect(text()).not.toContain("Harman");
    await click(button("Pre 2020 earpad revision"));
    expect(sentBy("eq_pick")).toEqual([
      { output: "usb:dac", versionId: "opra:old", trial: false },
    ]);
    expect(isMain()).toBe(true);
  });

  it("can be used without knowing the version", async () => {
    await search();
    await click(option("HIFIMAN Sundara"));
    await click(button(/^Not sure/));
    expect(sentBy("eq_pick")).toEqual([
      { output: "usb:dac", versionId: "autoeq:sundara", trial: false },
    ]);
  });

  it("leads back to the results from the question", async () => {
    await search();
    await click(option("HIFIMAN Sundara"));
    await key("Escape");
    expect((searchBox() as HTMLInputElement).value).toBe("h");
    expect(options()).toHaveLength(2);
    await click(button("Back"));
    expect(isMain()).toBe(true);
  });

  it("is marked if it is the one in use", async () => {
    await search();
    expect(option("Sennheiser HD 650").getAttribute("aria-selected")).toBe(
      "true",
    );
    expect(option("HIFIMAN Sundara").getAttribute("aria-selected")).toBe(
      "false",
    );
  });
});

describe("another output", () => {
  const speakers = outputView({ key: "speakers", name: "Speakers" });

  it("keeps the view and gets nothing of it", async () => {
    const { becomes } = await openChange();
    await type(searchBox(), "h");
    await becomes({ current: speakers });
    expect(text()).toContain("For iFi Zen DAC");
    expect(text()).toContain(
      "SONE now plays on Speakers, so you won't hear changes made here.",
    );
    await click(option("HIFIMAN Sundara"));
    expect(text()).toContain("For iFi Zen DAC");
    await click(button(/^Not sure/));
    expect(sentBy("eq_pick")[0].output).toBe("usb:dac");
    expect(text()).toContain("For Speakers");
  });

  it("doesn't get a preset of yours either", async () => {
    const { becomes } = await openChange();
    await becomes({ current: speakers });
    expect(option("Sennheiser HD 650").getAttribute("aria-selected")).toBe(
      "true",
    );
    await click(option("Late nights"));
    expect(sentBy("eq_use_preset")[0].output).toBe("usb:dac");
  });

  it("isn't mentioned while the output isn't known", async () => {
    const { becomes } = await openChange();
    await becomes({ current: outputView({ key: "", name: "" }) });
    expect(searchBox()).toBeTruthy();
    expect(text()).toContain("For iFi Zen DAC");
    expect(text()).not.toContain("SONE now plays");
  });
});

describe("the credit", () => {
  it("names the makers and OPRA, with links", async () => {
    await openChange();
    expect(text()).toContain("Presets by oratory1990 and AutoEq");
    expect(text()).toContain("OPRA is an open, community-run collection");
    expect(inPanel().getByRole("img", { name: "OPRA" })).toBeTruthy();
    await click(inPanel().getByRole("link", { name: "Learn more" }));
    expect(openUrl).toHaveBeenCalledWith(
      "https://github.com/opra-project/OPRA",
    );
    expect(isMain()).toBe(false);
  });
});

describe("names from outside", () => {
  it("are plain text everywhere", async () => {
    const name = "<img src=x> <maker>$t(common:play)</maker>";
    const model = foundModel(name, SUNDARA.model.versions, {
      ask: {
        options: [byOratory("a", `Harman Target • ${name}`)],
        notSure: "opra:a",
      },
    });
    answers.eq_search = [hit(model)];
    answers.eq_model = model;
    await openChange({ ...CHOSEN, presets: [ownPreset({ name })] });
    expect(options()).toEqual(["No preset", name]);
    await click(button(`Remove ${name}`));
    expect(isAlert(`Removed "${name}"`)).toBe(true);
    await type(searchBox(), "h");
    await click(option(name));
    expect(text()).toContain(`${name} sounds different`);
    expect(button(name)).toBeTruthy();
    expect(document.querySelector("img[src=x]")).toBeNull();
  });
});

describe("the keyboard", () => {
  it("can type at once, also after a mouse click", async () => {
    await openChange();
    expect(document.activeElement).toBe(searchBox());
    await key(" ");
    expect(playPause).not.toHaveBeenCalled();
  });

  const active = () => {
    const id = searchBox().getAttribute("aria-activedescendant");
    return id && nameOf(document.getElementById(id)!);
  };

  it("picks the first result with Enter", async () => {
    await openChange();
    await type(searchBox(), "h");
    expect(active()).toBe("Sennheiser HD 650");
    await key("Enter");
    expect(sentBy("eq_pick")[0].versionId).toBe("opra:hd650");
  });

  it("picks nothing with Enter while the results are of an older text", async () => {
    await openChange();
    await type(searchBox(), "h");
    const newer = later<ModelHit[]>();
    answers.eq_search = newer.promise;
    await type(searchBox(), "sundara");
    await key("Enter");
    expect(sentBy("eq_model")).toEqual([]);
    newer.resolve([hit(SUNDARA)]);
    await settle();
    await key("Enter");
    expect(sentBy("eq_model")).toEqual([{ modelId: "hifimansundara" }]);
  });

  it("walks through the results with the arrows", async () => {
    await openChange();
    await type(searchBox(), "h");
    await key("ArrowDown");
    expect(active()).toBe("HIFIMAN Sundara");
    await key("ArrowDown");
    expect(active()).toBe("HIFIMAN Sundara");
    await key("ArrowUp");
    expect(active()).toBe("Sennheiser HD 650");
    await key("ArrowDown");
    expect(document.activeElement).toBe(searchBox());
    await key("Enter");
    expect(text()).toContain("Which version do you have?");
  });

  it("changes nothing with Enter in an empty search, unless a preset was reached", async () => {
    await openChange();
    expect(active()).toBeNull();
    await key("Enter");
    expect(sent).toEqual([]);
    for (let i = 0; i < 3; i++) await key("ArrowDown");
    expect(active()).toBe("Late nights");
    await key("Enter");
    expect(sentBy("eq_use_preset")[0].id).toBe("own:1");
  });

  it("goes back one step with Escape and returns to where it came from", async () => {
    await openPanel(CHOSEN);
    await pressKeyOn(button("Change"));
    await key("Escape");
    expect(isMain()).toBe(true);
    expect(document.activeElement).toBe(button("Change"));
    await key("Escape");
    expect(panel()).toBeNull();
    expect(document.activeElement).toBe(eqButton());
  });

  it("gets nothing after the mouse, so Space pauses", async () => {
    await openChange();
    await key("Escape");
    expect(isMain()).toBe(true);
    await key(" ");
    expect(playPause).toHaveBeenCalledTimes(1);
  });

  it("can empty the search with one click and type on", async () => {
    await openChange();
    expect(inPanel().queryByLabelText("Clear search")).toBeNull();
    await type(searchBox(), "hd");
    await click(button("Clear search"));
    expect(searchBox()).toHaveProperty("value", "");
    expect(document.activeElement).toBe(searchBox());
    expect(options()).toContain("Late nights");
  });

  it("goes on from the search box after a preset was removed", async () => {
    const { becomes } = await openChange();
    await pressKeyOn(button("Remove Late nights"));
    await becomes({ presets: [headphones()] });
    expect(document.activeElement).toBe(searchBox());
  });

  it("keeps its place when the first choice replaces the button", async () => {
    const { becomes } = await openPanel();
    await pressKeyOn(button(/^Choose/));
    await type(searchBox(), "h");
    await key("Enter");
    await becomes(CHOSEN);
    expect(document.activeElement).toBe(button("Change"));
  });
});
