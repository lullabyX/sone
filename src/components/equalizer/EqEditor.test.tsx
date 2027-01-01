import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  screen,
  within,
} from "@testing-library/react";

vi.mock("@tauri-apps/api/core", async (original) => ({
  ...(await original<object>()),
  invoke: vi.fn(),
}));
vi.mock("@tauri-apps/api/event", async (original) => ({
  ...(await original<object>()),
  listen: () => Promise.resolve(() => {}),
}));

import type { Band, EqState, OutputView, Preset } from "../../api/equalizer";
import { currentVideoAtom } from "../../atoms/video";
import { DISMISS_PRIORITY, registerDismissable } from "../../lib/dismissStack";
import type { TidalVideo } from "../../types";
import {
  answers,
  click,
  commits,
  eqButton,
  key,
  later,
  mockBackend,
  openPanel,
  panel,
  playPause,
  pressKeyOn,
  sent,
  sentBy,
  settle,
  type,
} from "./testPanel";
import { CORRECTION, headphones, outputView, ownPreset } from "./testState";

const SPEAKERS = outputView({ key: "pci:spk", name: "Laptop speakers" });
const OPRA = "opra:hd650";
const ON = { changing: true, canHold: true, quieterDb: 5 };
const [LOW, PEAK] = CORRECTION;

const offs: (() => void)[] = [];

beforeEach(() => {
  vi.useFakeTimers();
  mockBackend();
  // The graph is 600 x 300, and not zoomed.
  vi.spyOn(Element.prototype, "clientWidth", "get").mockReturnValue(600);
  vi.spyOn(Element.prototype, "clientHeight", "get").mockReturnValue(300);
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockReturnValue(
    new DOMRect(0, 0, 600, 300),
  );
  Element.prototype.scrollIntoView = vi.fn();
});
afterEach(() => {
  offs.splice(0).forEach((off) => off());
  cleanup();
  vi.restoreAllMocks();
  vi.useRealTimers();
});

const editor = () =>
  screen.queryByRole("dialog", { name: /^(Edit correction|Advanced editor)$/ });
const inEditor = () => within(editor()!);
const button = (name: string | RegExp) =>
  inEditor().getByRole("button", { name });
const maybe = (name: string) => inEditor().queryByRole("button", { name });
const field = (name: string) =>
  inEditor().getByRole<HTMLInputElement>("spinbutton", { name });
/** The one in this row, whose text is its value. */
const shape = (row: number) =>
  inEditor().getByRole("combobox", { name: `Shape ${row}` });
const fields = () =>
  inEditor()
    .queryAllByRole<HTMLInputElement>("spinbutton")
    .map((f) => f.value);
const points = () => [
  ...editor()!.querySelectorAll<HTMLElement>("[data-point]"),
];
const line = (name: string) =>
  editor()!.querySelector(`[data-line="${name}"]`)?.getAttribute("d") ?? "";
/** The lowest and highest point of a line in the 300 px high graph. */
const extent = (name: string) => {
  const ys = line(name)
    .slice(1)
    .split("L")
    .map((p) => Number(p.split(",")[1]));
  return [Math.max(...ys), Math.min(...ys)];
};
const edits = () => sentBy("eq_edit_bands");
const lastBands = () => edits().slice(-1)[0].bands as Band[];
const PAUSE = 1000;

interface Sent {
  output: string;
  preset: string | null;
  bands: Band[];
  id: string;
  name: string;
}

interface Rig {
  over?: Partial<EqState>;
  presets?: Preset[];
  current?: Partial<OutputView>;
  byKeyboard?: boolean;
}

/** The editor over a backend that does what it is told. */
async function openEditor({
  over,
  presets = [headphones()],
  current = { preset: presets[0]?.id ?? null },
  byKeyboard = false,
}: Rig = {}) {
  let state: Partial<EqState> = {
    ...ON,
    presets,
    current: outputView(current),
    ...over,
  };
  const view = await openPanel(state);
  /** Changes the state here at once, and tells it a moment later. */
  const becomes = async (next: Partial<EqState>) => {
    state = { ...state, ...next };
    await view.becomes(next);
  };
  /** From inside a command: the event comes a moment after the answer. */
  const say = (next: Partial<EqState>) => {
    state = { ...state, ...next };
    view.tell(structuredClone(next), 5);
  };
  const change = (id: string, next: (p: Preset) => Preset) =>
    say({ presets: state.presets!.map((p) => (p.id === id ? next(p) : p)) });
  answers.eq_edit_bands = (args: unknown) => {
    const { output, preset, bands } = args as Sent;
    if (output === state.current!.key && preset !== state.current!.preset)
      return null;
    if (preset) {
      change(preset, (p) => ({ ...p, bands }));
      return preset;
    }
    const own = ownPreset({
      id: "own:new",
      name: "",
      unnamed: "customCorrection",
      bands,
      original: [],
    });
    say({
      presets: [...state.presets!, own],
      current: { ...state.current!, preset: own.id },
    });
    return own.id;
  };
  answers.eq_undo_edits = (args: unknown) => {
    const { id } = args as Sent;
    change(id, (p) => ({ ...p, bands: p.original }));
    return 7;
  };
  answers.eq_save_own = (args: unknown) => {
    const { name } = args as Sent;
    const { bands } = state.presets!.find(
      (p) => p.id === state.current!.preset,
    )!;
    const own = ownPreset({
      id: "own:copy",
      name,
      bands,
      original: bands,
    });
    say({
      presets: [...state.presets!, own],
      current: { ...state.current!, preset: own.id, alsoUsedOn: [] },
    });
    return own.id;
  };
  answers.eq_undo = true;
  const used = presets.find((p) => p.id === current.preset);
  const opener = within(panel()!).getByRole("button", {
    name:
      used?.kind === "headphones" || used?.bands.length
        ? "Edit correction"
        : "Advanced editor",
  });
  if (byKeyboard) {
    await key("Tab");
    await pressKeyOn(opener);
  } else await click(opener);
  return { ...view, becomes, state: () => state };
}

/** Types into a field as after a click. */
async function typeIn(name: string, text: string) {
  act(() => field(name).focus());
  await type(field(name), text);
}
const blur = () =>
  act(async () => (document.activeElement as HTMLElement).blur());

describe("opening and closing", () => {
  it("is called after what is there", async () => {
    await openEditor();
    expect(editor()!.getAttribute("aria-label")).toBe("Edit correction");
    expect(panel()).toBeNull();
    cleanup();
    await openEditor({ presets: [] });
    expect(editor()!.getAttribute("aria-label")).toBe("Advanced editor");
    cleanup();
    await openEditor({ presets: [ownPreset()] });
    expect(editor()!.getAttribute("aria-label")).toBe("Advanced editor");
    cleanup();
    // It is still a correction for these headphones.
    await openEditor({ presets: [headphones({ bands: [] })] });
    expect(editor()!.getAttribute("aria-label")).toBe("Edit correction");
  });

  it.each(["Done", "Escape"])("goes back to the panel with %s", async (how) => {
    await openEditor();
    if (how === "Done") await click(button("Done"));
    else await key("Escape");
    expect(editor()).toBeNull();
    expect(panel()).toBeTruthy();
    await key("Escape");
    expect(panel()).toBeNull();
  });

  it("closes everything with the equalizer button", async () => {
    await openEditor();
    await click(eqButton());
    expect(editor() ?? panel()).toBeNull();
  });

  it("closes everything with a click elsewhere, but not with one inside", async () => {
    await openEditor();
    await click(editor()!);
    expect(editor()).toBeTruthy();
    await click(screen.getByText("elsewhere"));
    expect(editor() ?? panel()).toBeNull();
  });

  it.each(["modal", "overlay"] as const)(
    "makes room for a %s",
    async (layer) => {
      await openEditor();
      act(
        () =>
          void offs.push(registerDismissable(DISMISS_PRIORITY[layer], vi.fn())),
      );
      expect(editor() ?? panel()).toBeNull();
    },
  );

  it("keeps the keyboard's place on both ways", async () => {
    await openEditor({ byKeyboard: true });
    expect(editor()!.contains(document.activeElement)).toBe(true);
    await key("Escape");
    expect(document.activeElement!.textContent).toBe("Edit correction");
  });

  it("leaves Space to the music after the mouse", async () => {
    await openEditor();
    await key(" ");
    await click(button("Add"));
    await settle(50);
    await key(" ");
    await key("Escape");
    await key(" ");
    expect(playPause).toHaveBeenCalledTimes(3);
  });
});

describe("the adjustments", () => {
  it("are listed in the preset's order", async () => {
    await openEditor();
    expect(fields()).toEqual(["105", "+5.5", "0.70", "3300", "-3.5", "2.70"]);
    expect(shape(1).textContent).toBe("Low shelf");
    expect(shape(2).textContent).toBe("Peak");
  });

  it("take exact values, one after the other", async () => {
    await openEditor();
    await typeIn("Frequency 1", "8,5");
    await key("Enter");
    await typeIn("Gain 1", "-2");
    await key("Enter");
    await typeIn("Q 2", ",5");
    await key("Enter");
    await settle(100);
    expect(lastBands()).toEqual([
      { ...LOW, freq: 8.5, gain: -2 },
      { ...PEAK, q: 0.5 },
    ]);
    expect(fields()).toEqual(["8.5", "-2.0", "0.70", "3300", "-3.5", "0.50"]);
    expect(edits()[0]).toMatchObject({ output: "usb:dac", preset: OPRA });
  });

  it("wait for a pause while someone types", async () => {
    await openEditor();
    for (const text of ["1", "12", "120"]) {
      await typeIn("Frequency 1", text);
      await settle(100);
    }
    expect(edits()).toEqual([]);
    expect(field("Frequency 1").getAttribute("aria-invalid")).toBe("false");
    await settle(PAUSE);
    expect(edits().map((e) => (e.bands as Band[])[0].freq)).toEqual([120]);
    expect(field("Frequency 1").value).toBe("120");
  });

  it("say in words what can't be used, and never send it", async () => {
    await openEditor();
    for (const [name, text, words] of [
      ["Frequency 1", "4", "Frequency must be between 5 and 24,000 Hz"],
      ["Gain 1", "-31", "Gain must be between -30 and +30 dB"],
      ["Q 1", "51", "Q must be between 0.1 and 50"],
      ["Gain 2", "-", "Enter a number"],
    ]) {
      const before = field(name).value;
      await typeIn(name, text);
      await settle(PAUSE);
      expect(field(name).getAttribute("aria-invalid")).toBe("true");
      expect(inEditor().getByText(words).closest("[id]")!.id).toBe(
        field(name).getAttribute("aria-describedby"),
      );
      await blur();
      expect(field(name).value).toBe(before);
      expect(field(name).getAttribute("aria-invalid")).toBe("false");
      expect(inEditor().queryByText(words)).toBeNull();
    }
    expect(edits()).toEqual([]);
  });

  it.each([
    ["at once", 0],
    ["after a while", PAUSE],
  ])("say nothing about a wrong one that was left %s", async (_, ms) => {
    await openEditor();
    await typeIn("Gain 2", "99");
    await settle(ms);
    await blur();
    await settle(PAUSE);
    expect(field("Gain 2").value).toBe("-3.5");
    expect(field("Gain 2").getAttribute("aria-invalid")).toBe("false");
    expect(inEditor().getByRole("status").textContent).toBe("");
    expect(edits()).toEqual([]);
  });

  it("say nothing about a wrong one whose row is gone", async () => {
    const { becomes } = await openEditor();
    await typeIn("Gain 2", "99");
    await settle(PAUSE);
    expect(inEditor().getByRole("status").textContent).not.toBe("");
    await becomes({ presets: [headphones({ bands: [LOW] })] });
    expect(inEditor().getByRole("status").textContent).toBe("");
  });

  it("step with the arrow keys, further with Shift", async () => {
    await openEditor();
    act(() => field("Gain 1").focus());
    await key("ArrowUp");
    await key("ArrowUp");
    expect(field("Gain 1").value).toBe("+5.7");
    await act(
      async () =>
        void fireEvent.keyDown(field("Gain 1"), {
          key: "ArrowDown",
          shiftKey: true,
        }),
    );
    expect(field("Gain 1").value).toBe("+4.7");
    act(() => field("Frequency 2").focus());
    await key("ArrowDown");
    expect(field("Frequency 2").value).toBe("3250");
    await settle(100);
    expect(lastBands()).toEqual([
      { ...LOW, gain: 4.7 },
      { ...PEAK, freq: 3250 },
    ]);
  });

  it("go back with Escape before the editor closes", async () => {
    await openEditor();
    await typeIn("Gain 1", "9");
    await settle(PAUSE);
    expect(lastBands()[0].gain).toBe(9);
    await typeIn("Gain 1", "9999");
    await key("Escape");
    await settle(100);
    expect(lastBands()[0].gain).toBe(5.5);
    expect(field("Gain 1").value).toBe("+5.5");
    expect(editor()).toBeTruthy();
    await key("Escape");
    expect(editor()).toBeNull();
  });

  it("keep what Enter confirmed", async () => {
    await openEditor();
    await typeIn("Gain 1", "9");
    await key("Enter");
    await key("Escape");
    await settle(100);
    expect(editor()).toBeNull();
    expect(lastBands()[0].gain).toBe(9);
  });

  it("aren't lost by closing at once", async () => {
    await openEditor();
    await typeIn("Gain 1", "9");
    await click(button("Done"));
    await settle(100);
    expect(lastBands()[0].gain).toBe(9);
  });

  it("aren't lost when a dialog closes the editor", async () => {
    await openEditor();
    await typeIn("Gain 1", "9");
    act(
      () =>
        void offs.push(registerDismissable(DISMISS_PRIORITY.modal, vi.fn())),
    );
    await settle(100);
    expect(editor()).toBeNull();
    expect(lastBands()[0].gain).toBe(9);
  });

  it("aren't lost when a click elsewhere closes the editor", async () => {
    await openEditor();
    await typeIn("Gain 1", "9");
    await click(screen.getByText("elsewhere"));
    await settle(100);
    expect(editor()).toBeNull();
    expect(lastBands()[0].gain).toBe(9);
  });

  it("change their shape", async () => {
    await openEditor();
    await click(shape(2));
    const list = screen.getByRole("listbox");
    expect(
      within(list)
        .getAllByRole("option")
        .map((o) => o.textContent),
    ).toEqual(["Peak", "Low shelf", "High shelf"]);
    await click(within(list).getByRole("option", { name: "High shelf" }));
    await settle(100);
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(lastBands()[1]).toEqual({ ...PEAK, shape: "highShelf" });
  });

  it("say which shape is set, and which one is marked in the list", async () => {
    await openEditor({ byKeyboard: true });
    const picker = shape(2);
    expect(picker.textContent).toBe("Peak");
    expect(picker.getAttribute("aria-expanded")).toBe("false");
    const marked = () =>
      document.getElementById(picker.getAttribute("aria-activedescendant")!);
    act(() => picker.focus());
    await key("ArrowDown");
    expect(marked()).toBe(screen.getByRole("option", { name: "Peak" }));
    await key("ArrowDown");
    expect(marked()).toBe(screen.getByRole("option", { name: "Low shelf" }));
    expect(marked()!.getAttribute("aria-selected")).toBe("false");
    expect(screen.getByRole("option", { selected: true }).textContent).toBe(
      "Peak",
    );
    expect(picker.getAttribute("aria-controls")).toBe(
      screen.getByRole("listbox").id,
    );
    await pressKeyOn(picker);
    expect(picker.textContent).toBe("Low shelf");
    expect(picker.hasAttribute("aria-activedescendant")).toBe(false);
  });

  it("change their shape with the keyboard", async () => {
    await openEditor({ byKeyboard: true });
    act(() => shape(1).focus());
    await key("ArrowDown");
    expect(screen.getByRole("listbox")).toBeTruthy();
    await key("Escape");
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(editor()).toBeTruthy();
    await key("ArrowDown");
    await key("ArrowUp");
    await pressKeyOn(shape(1));
    await settle(100);
    expect(lastBands()[0].shape).toBe("peak");
    expect(document.activeElement).toBe(shape(1));
  });

  describe("in the list of shapes", () => {
    /** Whether the key goes no further, to a shortcut for example. */
    const isTaken = async (k: string, init: KeyboardEventInit = {}) => {
      let isFree = true;
      const code = k === " " ? "Space" : `Key${k.toUpperCase()}`;
      await act(async () => {
        isFree = fireEvent.keyDown(document.activeElement!, {
          key: k,
          code,
          ...init,
        });
      });
      return !isFree;
    };
    const marked = (picker: HTMLElement) =>
      document.getElementById(
        picker.getAttribute("aria-activedescendant") ?? "",
      )?.textContent;

    it("a letter goes to the next one, and to no shortcut", async () => {
      await openEditor({ byKeyboard: true });
      act(() => shape(2).focus());
      await key("ArrowDown");
      expect(marked(shape(2))).toBe("Peak");
      expect(await isTaken("l")).toBe(true);
      expect(marked(shape(2))).toBe("Low shelf");
      expect(await isTaken("H")).toBe(true);
      expect(marked(shape(2))).toBe("High shelf");
      expect(await isTaken("m")).toBe(true);
      expect(marked(shape(2))).toBe("High shelf");
      await key("Home");
      expect(marked(shape(2))).toBe("Peak");
      await key("End");
      expect(marked(shape(2))).toBe("High shelf");
      await pressKeyOn(shape(2));
      await settle(100);
      expect(lastBands()[1].shape).toBe("highShelf");
    });

    it("typing opens a closed one that has the focus", async () => {
      await openEditor({ byKeyboard: true });
      act(() => shape(1).focus());
      expect(await isTaken("m")).toBe(true);
      expect(screen.queryByRole("listbox")).toBeNull();
      expect(await isTaken("p")).toBe(true);
      expect(marked(shape(1))).toBe("Peak");
      expect(edits()).toEqual([]);
    });

    it("keys work without the focus too, but Space still pauses", async () => {
      await openEditor();
      await click(shape(2));
      expect(document.activeElement).toBe(document.body);
      expect(await isTaken("l")).toBe(true);
      expect(await isTaken(" ")).toBe(true);
      expect(playPause).toHaveBeenCalled();
      expect(marked(shape(2))).toBe("Low shelf");
      await key("Enter");
      expect(screen.queryByRole("listbox")).toBeNull();
      await settle(100);
      expect(lastBands()[1].shape).toBe("lowShelf");
      expect(await isTaken("l")).toBe(false);
    });

    it("shortcuts with Ctrl or Alt go on working", async () => {
      await openEditor({ byKeyboard: true });
      act(() => shape(2).focus());
      await key("ArrowDown");
      expect(await isTaken("l", { altKey: true })).toBe(false);
      expect(await isTaken("l", { ctrlKey: true })).toBe(false);
      expect(marked(shape(2))).toBe("Peak");
    });

    it("scrolling closes it only if its button moves", async () => {
      await openEditor();
      await click(shape(2));
      fireEvent.scroll(screen.getByText("elsewhere"));
      expect(screen.queryByRole("listbox")).toBeTruthy();
      fireEvent.scroll(shape(2).closest(".overflow-y-scroll")!);
      expect(screen.queryByRole("listbox")).toBeNull();
    });

    it("switching the equalizer off closes it", async () => {
      const { becomes } = await openEditor();
      await click(shape(2));
      await becomes({ current: outputView({ preset: OPRA, on: false }) });
      expect(screen.queryByRole("listbox")).toBeNull();
      await becomes({ current: outputView({ preset: OPRA }) });
      expect(screen.queryByRole("listbox")).toBeNull();
    });
  });

  it("go one at a time when × is double-clicked", async () => {
    await openEditor();
    await click(button("Remove adjustment 1"));
    // The next one has moved up.
    await click(button("Remove adjustment 1"), 2);
    await settle(100);
    expect(lastBands()).toEqual([PEAK]);
    // Going on clicking is meant.
    await click(button("Remove adjustment 1"), 3);
    await settle(100);
    expect(lastBands()).toEqual([]);
  });

  it.each(["Save", "Cancel"])(
    "are asked a name for with a double click that ends on %s",
    async (name) => {
      await openEditor();
      await click(button("Save as new"));
      await click(button(name), 2);
      await settle(100);
      expect(sentBy("eq_save_own")).toEqual([]);
      expect(document.activeElement).toBe(inEditor().getByRole("textbox"));
      await click(button("Save"));
      expect(sentBy("eq_save_own")).toHaveLength(1);
    },
  );

  it("can be removed, down to the last", async () => {
    await openEditor({ byKeyboard: true });
    await pressKeyOn(button("Remove adjustment 1"));
    expect(document.activeElement).toBe(button("Remove adjustment 1"));
    await settle(100);
    expect(lastBands()).toEqual([PEAK]);
    await pressKeyOn(button("Remove adjustment 1"));
    expect(document.activeElement).toBe(button("Add"));
    await settle(100);
    expect(lastBands()).toEqual([]);
    expect(editor()!.textContent).toContain("Nothing here yet");
    expect(editor()!.textContent).toContain("Sennheiser HD 650");
  });

  it("are added without changing the sound", async () => {
    await openEditor();
    await click(button("Add"));
    await settle(100);
    expect(lastBands()).toEqual([
      LOW,
      PEAK,
      { shape: "peak", freq: 1000, gain: 0, q: 1 },
    ]);
    expect(document.activeElement).toBe(document.body);
    cleanup();
    await openEditor({ byKeyboard: true });
    await pressKeyOn(button("Add"));
    expect(document.activeElement).toBe(field("Frequency 3"));
  });

  it("stop at 32, and say so", async () => {
    const many = Array.from({ length: 31 }, () => PEAK);
    await openEditor({ presets: [headphones({ bands: many })] });
    const reason = "A preset can have at most 32 adjustments";
    expect(inEditor().queryByText(reason)).toBeNull();
    await click(button("Add"));
    await settle(100);
    expect(lastBands()).toHaveLength(32);
    expect(button("Add").getAttribute("aria-disabled")).toBe("true");
    expect(inEditor().getByText(reason)).toBeTruthy();
    const before = edits().length;
    await click(button("Add"));
    await settle(100);
    expect(edits()).toHaveLength(before);
  });

  it("make a preset from nothing, and stay with it", async () => {
    await openEditor({ presets: [] });
    expect(editor()!.textContent).toContain("Nothing here yet");
    await click(button("Add"));
    await click(button("Add"));
    await settle(200);
    expect(edits().map((e) => e.preset)).toEqual([null]);
    expect(lastBands()).toHaveLength(2);
    expect(editor()!.getAttribute("aria-label")).toBe("Edit correction");
    expect(editor()!.textContent).toContain("Custom correction");
    await click(button("Remove adjustment 2"));
    await settle(100);
    expect(edits().slice(-1)[0].preset).toBe("own:new");
    expect(maybe("Undo all edits")).toBeNull();
  });
});

describe("a preset made from nothing", () => {
  it("is followed when its event comes before the answer", async () => {
    await openEditor({ presets: [] });
    const make = answers.eq_edit_bands as (args: unknown) => string;
    answers.eq_edit_bands = async (args: unknown) => {
      const id = make(args);
      await new Promise((r) => setTimeout(r, 50));
      return id;
    };
    await click(button("Add"));
    for (let i = 0; i < 10; i++) {
      await settle(20);
      expect(editor()).toBeTruthy();
    }
    expect(editor()!.textContent).toContain("Custom correction");
  });

  it("isn't made by something added and removed at once", async () => {
    await openEditor({ presets: [] });
    await click(button("Add"));
    await click(button("Remove adjustment 1"));
    await settle(100);
    expect(edits()).toEqual([]);
    expect(editor()!.textContent).toContain("Nothing here yet");
  });
});

describe("sending", () => {
  it("waits for each answer, then sends the last", async () => {
    await openEditor();
    const first = later<string>();
    answers.eq_edit_bands = () => first.promise;
    act(() => field("Gain 1").focus());
    await key("ArrowUp");
    await settle(50);
    for (let i = 0; i < 5; i++) {
      await key("ArrowUp");
      await settle(50);
    }
    expect(edits()).toHaveLength(1);
    answers.eq_edit_bands = OPRA;
    await act(async () => first.resolve(OPRA));
    await settle(50);
    expect(edits().map((e) => (e.bands as Band[])[0].gain)).toEqual([5.6, 6.1]);
  });

  it("shows the old values again when it fails", async () => {
    await openEditor();
    answers.eq_edit_bands = () => Promise.reject(new Error("disk"));
    await click(button("Remove adjustment 1"));
    expect(fields()).toHaveLength(3);
    await settle(50);
    expect(fields()).toHaveLength(6);
    expect(screen.getByText("An unexpected error occurred")).toBeTruthy();
  });
});

describe("undoing all edits", () => {
  const edited = headphones({ bands: [LOW] });

  it("is offered only when there is something to go back to", async () => {
    await openEditor();
    expect(maybe("Undo all edits")).toBeNull();
    const isMarked = () => editor()!.textContent!.includes("· Edited by you");
    expect(isMarked()).toBe(false);
    cleanup();
    await openEditor({ presets: [edited] });
    expect(maybe("Undo all edits")).toBeTruthy();
    expect(isMarked()).toBe(true);
    expect(editor()!.textContent).toContain("Preset by oratory1990");
    cleanup();
    await openEditor({ presets: [ownPreset({ bands: [LOW] })] });
    expect(maybe("Undo all edits")).toBeNull();
    cleanup();
    await openEditor({
      presets: [ownPreset({ bands: [LOW], original: CORRECTION })],
    });
    expect(maybe("Undo all edits")).toBeTruthy();
  });

  it("can be undone itself", async () => {
    await openEditor({ presets: [edited] });
    await click(button("Undo all edits"));
    await settle(100);
    expect(sentBy("eq_undo_edits")).toEqual([{ id: OPRA }]);
    expect(fields()).toHaveLength(6);
    expect(screen.getByText("All edits undone")).toBeTruthy();
    await click(screen.getByRole("button", { name: "Undo" }));
    expect(sentBy("eq_undo")).toEqual([{ token: 7 }]);
    expect(editor()).toBeTruthy();
  });

  it("comes after the last edit", async () => {
    await openEditor({ presets: [edited] });
    await typeIn("Gain 1", "9");
    await click(button("Undo all edits"));
    await settle(100);
    expect(sent.map(([cmd]) => cmd)).toEqual([
      "eq_edit_bands",
      "eq_undo_edits",
    ]);
    expect(fields()).toHaveLength(6);
  });
});

describe("a separate copy", () => {
  it("is offered always, and more so when others use the preset", async () => {
    await openEditor();
    expect(button("Save as new")).toBeTruthy();
    expect(editor()!.textContent).not.toContain("Also used on");
    cleanup();
    const alsoUsedOn = [
      { key: "default", name: "" },
      { key: "x", name: "<b>TV</b>" },
    ];
    await openEditor({ current: { preset: OPRA, alsoUsedOn } });
    expect(editor()!.textContent).toContain(
      "Also used on Default output, <b>TV</b>",
    );
  });

  it("is what gets edited from then on", async () => {
    await openEditor();
    await click(button("Save as new"));
    const name = screen.getByRole("textbox", { name: "Preset name" });
    await type(name, "Mine");
    await act(async () => void fireEvent.submit(name));
    await settle(100);
    expect(sentBy("eq_save_own")).toEqual([
      { output: "usb:dac", preset: OPRA, name: "Mine" },
    ]);
    expect(editor()!.textContent).toContain("Mine");
    await click(button("Remove adjustment 1"));
    await settle(100);
    expect(edits().slice(-1)[0].preset).toBe("own:copy");
  });

  it("leaves the name out when it is the suggested one", async () => {
    await openEditor();
    await click(button("Save as new"));
    await act(async () => void fireEvent.submit(screen.getByRole("textbox")));
    await settle(100);
    expect(sentBy("eq_save_own")).toEqual([
      { output: "usb:dac", preset: OPRA, name: "" },
    ]);
  });

  it("isn't made of another preset, and keeps the name that was typed", async () => {
    const { becomes } = await openEditor();
    await click(button("Save as new"));
    answers.eq_save_own = () => Promise.reject({ kind: "presetSwitched" });
    const name = screen.getByRole<HTMLInputElement>("textbox");
    await type(name, "Mine");
    await act(async () => void fireEvent.submit(name));
    await becomes({ current: outputView() });
    await settle(100);
    expect(
      screen.getByText(
        "The preset was switched in the meantime, so nothing was saved",
      ),
    ).toBeTruthy();
    expect(screen.getByRole<HTMLInputElement>("textbox").value).toBe("Mine");
    await click(button("Cancel"));
    expect(editor()).toBeNull();
    expect(panel()).toBeTruthy();
  });

  it("keeps the name if it can't be saved", async () => {
    await openEditor();
    await click(button("Save as new"));
    answers.eq_save_own = () => Promise.reject(new Error("disk"));
    await act(async () => void fireEvent.submit(screen.getByRole("textbox")));
    await settle(100);
    expect(screen.getByRole("textbox")).toBeTruthy();
    expect(editor()!.textContent).toContain("Sennheiser HD 650");
  });
});

describe("the graph", () => {
  const point = (i: number) => points()[i];
  const at = (el: HTMLElement) => ({
    clientX: (parseFloat(el.style.left) / 100) * 600,
    clientY: (parseFloat(el.style.top) / 100) * 300,
  });
  /** As a browser does it: the second one takes the focus from a field. */
  const press = (i: number) =>
    act(async () => {
      const init = { buttons: 1, ...at(point(i)) };
      fireEvent.pointerDown(point(i), { pointerId: 1, ...init });
      fireEvent.mouseDown(point(i), init);
    });
  const move = async (clientX: number, clientY: number) => {
    await act(
      async () =>
        void fireEvent.pointerMove(window, {
          pointerId: 1,
          buttons: 1,
          clientX,
          clientY,
        }),
    );
    await settle(40);
  };
  const release = async (clientX: number, clientY: number) => {
    await act(
      async () =>
        void fireEvent.pointerUp(window, { pointerId: 1, clientX, clientY }),
    );
    await settle(100);
  };

  it("shows the correction and a point for each adjustment, not the dots", async () => {
    await openEditor();
    expect(points()).toHaveLength(2);
    expect(line("correction")).toMatch(/^M/);
    expect(inEditor().queryAllByRole("slider")).toEqual([]);
  });

  it("says that the dots still apply, if they do", async () => {
    await openEditor();
    expect(editor()!.textContent).not.toMatch(/dots/);
    cleanup();
    await openEditor({ current: { preset: OPRA, taste: [3, 0, 0, 0, 0] } });
    expect(editor()!.textContent).toContain(
      "Your five dots still apply on top",
    );
  });

  it("grows until everything fits", async () => {
    await openEditor({
      presets: [headphones({ bands: [{ ...PEAK, gain: -21 }] })],
    });
    const [lowest] = extent("correction");
    expect(lowest).toBeGreaterThan(200);
    expect(lowest).toBeLessThan(300);
    expect(parseFloat(point(0).style.top)).toBeLessThan(100);
    cleanup();
    const pile = Array.from({ length: 32 }, () => ({ ...PEAK, gain: 30 }));
    await openEditor({ presets: [headphones({ bands: pile })] });
    expect(extent("correction")[1]).toBeGreaterThan(0);
  });

  it("marks the row's adjustment, by pointer and by focus", async () => {
    await openEditor();
    const marked = () => points().map((p) => p.hasAttribute("data-marked"));
    expect(line("marked")).toBe("");
    act(() => field("Gain 1").focus());
    expect(marked()).toEqual([true, false]);
    const first = line("marked");
    expect(first).not.toBe("");
    fireEvent.pointerEnter(field("Gain 2").closest("[data-band]")!);
    expect(marked()).toEqual([false, true]);
    expect(line("marked")).not.toBe(first);
    fireEvent.pointerLeave(field("Gain 2").closest("[data-band]")!);
    expect(marked()).toEqual([true, false]);
    await blur();
    expect(marked()).toEqual([false, false]);
  });

  it("moves a point, with its numbers, and sends the last place", async () => {
    await openEditor();
    await press(1);
    const from = at(point(1));
    await move(from.clientX, from.clientY + 25);
    // 24 dB over 300 px.
    expect(field("Gain 2").value).toBe("-5.5");
    expect(field("Frequency 2").value).toBe("3300");
    await move(from.clientX - 100, from.clientY + 25);
    const freq = Number(field("Frequency 2").value);
    expect(freq).toBeGreaterThan(1000);
    expect(freq).toBeLessThan(1200);
    await release(from.clientX - 100, from.clientY + 50);
    expect(lastBands()).toEqual([LOW, { ...PEAK, freq, gain: -7.5 }]);
    expect(field("Gain 2").value).toBe("-7.5");
    expect(edits()).toHaveLength(3);
  });

  it("doesn't render or change its scale during a drag", async () => {
    await openEditor();
    await settle(500);
    await press(0);
    await move(200, 100);
    const scale = editor()!.querySelector("[data-scale]")!.textContent;
    commits.count = 0;
    for (let i = 0; i < 20; i++) await move(200 + i, 100 - i * 12);
    expect(commits.count).toBe(0);
    expect(edits().length).toBeGreaterThan(10);
    expect(editor()!.querySelector("[data-scale]")!.textContent).toBe(scale);
    // It can't be pulled out of the graph.
    expect(field("Gain 1").value).toBe("+12.0");
    await release(219, -128);
    expect(lastBands()[0].gain).toBe(12);
    expect(editor()!.querySelector("[data-scale]")!.textContent).not.toBe(
      scale,
    );
  });

  it("puts the point back with Escape, and stays open", async () => {
    await openEditor();
    await press(1);
    const before = at(point(1));
    await move(200, 200);
    await key("Escape");
    await settle(100);
    expect(at(point(1))).toEqual(before);
    expect(fields().slice(3)).toEqual(["3300", "-3.5", "2.70"]);
    expect(lastBands()).toEqual(CORRECTION);
    expect(editor()).toBeTruthy();
    await key(" ");
    expect(playPause).toHaveBeenCalled();
  });

  const scale = () => editor()!.querySelector("[data-scale]")!.textContent;
  const gains = () => lastBands().map((b) => b.gain);

  it.each([0, 120])(
    "keeps what was just typed when a point is dragged, %d ms per answer",
    async (ms) => {
      await openEditor();
      const answer = answers.eq_edit_bands as (args: unknown) => unknown;
      answers.eq_edit_bands = async (args: unknown) => {
        await new Promise((r) => setTimeout(r, ms));
        return answer(args);
      };
      await typeIn("Gain 1", "-30");
      const before = scale();
      await press(1);
      const { clientX, clientY } = at(point(1));
      await move(clientX, clientY + 10);
      commits.count = 0;
      for (let i = 1; i <= 10; i++) await move(clientX, clientY + i * 5);
      expect(commits.count).toBe(0);
      expect(scale()).toBe(before);
      expect(field("Gain 1").value).toBe("-30.0");
      await release(clientX, clientY + 50);
      await settle(500);
      expect(gains()).toEqual([-30, -7.5]);
      expect(scale()).not.toBe(before);
    },
  );

  it("drags on from what was just typed for the same point", async () => {
    await openEditor();
    await typeIn("Gain 2", "-9");
    const { clientX, clientY } = at(point(1));
    await press(1);
    await move(clientX, clientY + 25);
    expect(field("Gain 2").value).toBe("-11.0");
    await key("Escape");
    await settle(100);
    expect(gains()).toEqual([LOW.gain, -9]);
    expect(field("Gain 2").value).toBe("-9.0");
  });

  it("puts only the point back with Escape, not what was typed", async () => {
    await openEditor();
    await typeIn("Gain 1", "-9");
    await press(1);
    await move(200, 200);
    await key("Escape");
    await settle(100);
    expect(lastBands()).toEqual([{ ...LOW, gain: -9 }, PEAK]);
    expect(editor()).toBeTruthy();
  });

  it("keeps a shape chosen during a drag", async () => {
    await openEditor();
    await press(1);
    const { clientX, clientY } = at(point(1));
    await move(clientX, clientY + 25);
    act(() => shape(2).focus());
    await key("ArrowDown");
    await key("ArrowDown");
    await pressKeyOn(shape(2));
    await move(clientX, clientY + 50);
    await release(clientX, clientY + 50);
    expect(lastBands()).toEqual([
      LOW,
      { ...PEAK, shape: "lowShelf", gain: -7.5 },
    ]);
  });

  it.each([
    [0, 2],
    [1, 1],
  ])(
    "ends a drag of point %d where it is when adjustment %d is removed",
    async (dragged, removed) => {
      await openEditor();
      await press(dragged);
      const { clientX, clientY } = at(point(dragged));
      await move(clientX, clientY + 25);
      await pressKeyOn(button(`Remove adjustment ${removed}`));
      await settle(50);
      const place = at(point(0));
      await move(clientX, clientY + 50);
      expect(at(point(0))).toEqual(place);
      await release(clientX, clientY + 50);
      const band = CORRECTION[dragged];
      expect(lastBands()).toEqual([{ ...band, gain: band.gain - 2 }]);
    },
  );

  it("takes over what the backend changes during a drag", async () => {
    const { becomes } = await openEditor();
    await press(1);
    const { clientX, clientY } = at(point(1));
    await move(clientX, clientY + 25);
    const louder = headphones({ bands: [{ ...LOW, gain: 1 }, PEAK] });
    await becomes({ presets: [louder] });
    expect(field("Gain 1").value).toBe("+1.0");
    await move(clientX, clientY + 50);
    await release(clientX, clientY + 50);
    expect(gains()).toEqual([1, -7.5]);
  });

  it("ends a drag when another adjustment takes the point's place", async () => {
    const { becomes } = await openEditor();
    await press(1);
    await move(at(point(1)).clientX, 200);
    await settle(50);
    const before = edits().length;
    const other = { ...PEAK, freq: 200, gain: 4 };
    await becomes({ presets: [headphones({ bands: [LOW, other] })] });
    const place = at(point(1));
    expect(fields().slice(3)).toEqual(["200", "+4.0", "2.70"]);
    await move(300, 50);
    expect(at(point(1))).toEqual(place);
    await release(300, 50);
    expect(edits()).toHaveLength(before);
    expect(fields().slice(3)).toEqual(["200", "+4.0", "2.70"]);
    await press(1);
    await move(place.clientX, place.clientY + 25);
    await release(place.clientX, place.clientY + 25);
    expect(lastBands()).toEqual([LOW, { ...other, gain: 2 }]);
  });

  it("goes on when only another point changes meanwhile", async () => {
    const { becomes } = await openEditor();
    await press(1);
    const { clientX, clientY } = at(point(1));
    await move(clientX, clientY + 25);
    await settle(50);
    const [, step] = lastBands();
    expect(step).not.toEqual(PEAK);
    await move(clientX, clientY + 50);
    await settle(50);
    const other = { ...LOW, gain: 1 };
    await becomes({ presets: [headphones({ bands: [other, step] })] });
    await move(clientX, clientY + 75);
    await release(clientX, clientY + 75);
    const [first, second] = lastBands();
    expect(first).toEqual(other);
    expect(second.gain).toBeLessThan(step.gain - 1);
  });

  it("goes on from an earlier place of the same point", async () => {
    const { becomes } = await openEditor();
    await typeIn("Gain 2", "-6");
    await settle(100);
    await press(1);
    const { clientX, clientY } = at(point(1));
    await move(clientX, clientY + 25);
    await move(clientX, clientY + 50);
    const back = { ...PEAK, gain: -6 };
    await becomes({ presets: [headphones({ bands: [back, back] })] });
    await release(clientX, clientY + 50);
    // The graph is 36 dB high by now.
    expect(gains()).toEqual([-6, -12]);
  });

  it("keeps a point inside that was typed further out than it shows", async () => {
    await openEditor();
    await typeIn("Gain 1", "-30");
    await press(1);
    const { clientX, clientY } = at(point(1));
    await move(clientX, clientY + 10);
    expect(point(0).style.top).toBe("100%");
    await release(clientX, clientY + 10);
    expect(parseFloat(point(0).style.top)).toBeLessThan(100);
  });

  it("ends a drag when the backend changes the number of points", async () => {
    const { becomes } = await openEditor();
    await press(1);
    await move(at(point(1)).clientX, 200);
    await settle(50);
    const before = edits().length;
    await becomes({ presets: [headphones({ bands: [PEAK] })] });
    await move(300, 50);
    await release(300, 50);
    expect(edits()).toHaveLength(before);
    expect(fields()).toEqual(["3300", "-3.5", "2.70"]);
  });

  it("shows the numbers of the backend when it ends a drag", async () => {
    const { becomes } = await openEditor();
    await press(1);
    await move(at(point(1)).clientX, 200);
    expect(field("Gain 2").value).toBe("-4.0");
    await becomes({ presets: [headphones({ bands: [LOW, PEAK, LOW] })] });
    expect(field("Gain 2").value).toBe("-3.5");
  });

  it("doesn't pull in a point that was typed further out", async () => {
    await openEditor();
    await typeIn("Gain 2", "-30");
    const { clientX, clientY } = at(point(1));
    await press(1);
    await move(clientX - 50, clientY - 5);
    expect(Number(field("Gain 2").value)).toBeLessThan(-29);
  });

  it("ends a drag when the output changes", async () => {
    const { becomes } = await openEditor();
    await press(1);
    const { clientX, clientY } = at(point(1));
    await move(clientX, clientY + 25);
    await becomes({ current: SPEAKERS });
    await settle(50);
    await move(clientX, clientY + 100);
    await release(clientX, clientY + 100);
    expect(edits().slice(-1)[0]).toEqual({
      output: "usb:dac",
      preset: OPRA,
      bands: [LOW, { ...PEAK, gain: -5.5 }],
    });
    expect(field("Gain 2").value).toBe("-5.5");
    expect(editor()).toBeTruthy();
    await press(1);
    await move(clientX, clientY + 50);
    await release(clientX, clientY + 50);
    expect(gains()).toEqual([LOW.gain, -7.5]);
  });

  it("can't be dragged while the equalizer is off", async () => {
    await openEditor({ current: { preset: OPRA, on: false } });
    await press(1);
    await move(300, 50);
    await release(300, 50);
    await settle(50);
    expect(edits()).toEqual([]);
  });

  it("keeps the last place when it is closed during a drag", async () => {
    await openEditor();
    await press(1);
    await move(at(point(1)).clientX, 200);
    act(
      () =>
        void offs.push(registerDismissable(DISMISS_PRIORITY.modal, vi.fn())),
    );
    await settle(100);
    expect(editor()).toBeNull();
    expect(lastBands()[1].gain).toBe(-4);
  });
});

describe("where else it is used", () => {
  const open = async (needed: number) => {
    const alsoUsedOn = [{ key: SPEAKERS.key, name: SPEAKERS.name }];
    await openEditor({ current: { preset: OPRA, alsoUsedOn } });
    const line = inEditor().getByText("Also used on Laptop speakers");
    // It is 600 px wide.
    Object.defineProperty(line, "scrollWidth", { value: needed });
    return line;
  };
  /** Something appears under a resting pointer with the same event. */
  const enter = (line: HTMLElement, screenX: number) => {
    act(() => void fireEvent.pointerEnter(line, { screenX }));
    return line.title;
  };
  const moveTo = (screenX: number) =>
    act(() => void fireEvent.pointerMove(document.body, { screenX }));

  it("needs no tip if it can be read", async () => {
    const line = await open(600);
    moveTo(10);
    expect(enter(line, 20)).toBe("");
  });

  it("has a tip if it is cut off", async () => {
    const line = await open(601);
    moveTo(10);
    expect(enter(line, 20)).toBe("Laptop speakers");
  });

  it("has none while the pointer rests where the line appears", async () => {
    const line = await open(601);
    expect(enter(line, 20)).toBe("");
    moveTo(20);
    expect(enter(line, 20)).toBe("");
    moveTo(10);
    expect(enter(line, 20)).toBe("Laptop speakers");
    moveTo(20);
    expect(enter(line, 20)).toBe("");
  });
});

describe("whose correction it is", () => {
  it("stays with its output, and says so", async () => {
    const { becomes } = await openEditor();
    await becomes({ current: SPEAKERS });
    expect(editor()!.textContent).toContain("For iFi Zen DAC");
    expect(editor()!.textContent).toContain(
      "SONE now plays on Laptop speakers",
    );
    expect(button("Hold for original").getAttribute("aria-disabled")).toBe(
      "true",
    );
    await click(button("Remove adjustment 1"));
    await settle(100);
    expect(edits()).toEqual([
      { output: "usb:dac", preset: OPRA, bands: [PEAK] },
    ]);
    const onOff = inEditor().getByRole("switch");
    await click(onOff);
    await settle(50);
    expect(sentBy("eq_set_on")).toEqual([{ output: "usb:dac", on: false }]);
    expect(onOff.getAttribute("aria-checked")).toBe("false");
  });

  it("follows a preset made while SONE plays elsewhere", async () => {
    const { becomes, tell } = await openEditor({ presets: [] });
    await becomes({ current: SPEAKERS });
    const own = ownPreset({
      id: "own:new",
      name: "",
      unnamed: "customCorrection",
      bands: [PEAK],
    });
    answers.eq_edit_bands = () => {
      tell({ presets: [own] }, 5);
      return own.id;
    };
    await click(button("Add"));
    await settle(200);
    expect(editor()!.textContent).toContain("Custom correction");
    await click(button("Remove adjustment 1"));
    await settle(50);
    expect(edits().slice(-1)[0]).toMatchObject({
      output: "usb:dac",
      preset: own.id,
    });
  });

  it.each([
    ["it is removed", { current: outputView(), presets: [] }],
    ["nothing is chosen", { current: outputView() }],
    [
      "another one is chosen",
      {
        current: outputView({ preset: "own:1" }),
        presets: [headphones(), ownPreset()],
      },
    ],
    ["it is removed elsewhere", { current: SPEAKERS, presets: [] }],
  ])("goes back to the panel when %s", async (_, next) => {
    const { becomes } = await openEditor();
    await becomes(next);
    expect(editor()).toBeNull();
    expect(panel()).toBeTruthy();
    expect(edits()).toEqual([]);
  });

  it("doesn't open the panel for an answer after closing", async () => {
    await openEditor();
    const answer = later<null>();
    answers.eq_edit_bands = () => answer.promise;
    await click(button("Remove adjustment 1"));
    await settle(50);
    await click(eqButton());
    await act(async () => answer.resolve(null));
    await settle(100);
    expect(editor()).toBeNull();
    expect(panel()).toBeNull();
  });

  it("goes back when the backend says that another one is in use", async () => {
    const { becomes } = await openEditor();
    await becomes({ current: SPEAKERS });
    answers.eq_edit_bands = null;
    await click(button("Remove adjustment 1"));
    await settle(100);
    expect(editor()).toBeNull();
    expect(panel()).toBeTruthy();
    expect(document.querySelector(".sone-toasts")).toBeNull();
  });
});

describe("the same states as the panel", () => {
  it("bit-perfect", async () => {
    const { becomes } = await openEditor();
    await becomes({ status: "bitPerfect" });
    expect(screen.getByText("Not available in bit-perfect mode")).toBeTruthy();
    expect(screen.queryByRole("spinbutton")).toBeNull();
    await becomes({ status: "ready" });
    expect(fields()).toHaveLength(6);
    await becomes({ status: "bitPerfect" });
    await key("Escape");
    expect(editor() ?? panel()).toBeNull();
  });

  it("switched off", async () => {
    await openEditor({
      current: { preset: OPRA, on: false },
      over: { canHold: false },
    });
    for (const name of ["Add", "Save as new"])
      expect(button(name).getAttribute("aria-disabled")).toBe("true");
    await click(button("Add"));
    await settle(50);
    expect(edits()).toEqual([]);
    expect(field("Gain 1").disabled).toBe(true);
    await click(inEditor().getByRole("switch"));
    expect(sentBy("eq_set_on")).toEqual([{ output: "usb:dac", on: true }]);
  });

  it("the output isn't known for a moment", async () => {
    const { becomes } = await openEditor();
    await becomes({ current: outputView({ key: "", name: "" }) });
    expect(fields()).toHaveLength(6);
    expect(editor()!.textContent).toContain("For iFi Zen DAC");
  });

  it("waiting for the next track, quieter, video", async () => {
    const { becomes, store } = await openEditor();
    expect(editor()!.textContent).toContain("Plays about 5 dB quieter");
    await becomes({ status: "afterTrack" });
    expect(editor()!.textContent).toContain("Starts with the next track");
    act(() => store.set(currentVideoAtom, { id: 1 } as TidalVideo));
    expect(editor()!.textContent).toContain(
      "The equalizer doesn't change video sound",
    );
  });

  it("holding for the original", async () => {
    await openEditor();
    await act(
      async () =>
        void fireEvent.pointerDown(button("Hold for original"), { buttons: 1 }),
    );
    await settle(300);
    expect(sentBy("eq_hold")).toEqual([{ output: "usb:dac", on: true }]);
  });
});

describe("the list of adjustments", () => {
  const fade = () =>
    screen.getByRole("dialog").querySelector<HTMLElement>("[data-more]")!;

  it("fades out at the bottom while more follow, so no row looks cut off", async () => {
    // Taller than the 300px it has.
    const height = vi
      .spyOn(Element.prototype, "scrollHeight", "get")
      .mockReturnValue(520);
    await openEditor();
    expect(fade().dataset.more).toBe("true");
    const list = fade().previousElementSibling!;
    vi.spyOn(list, "scrollTop", "get").mockReturnValue(220);
    fireEvent.scroll(list);
    expect(fade().dataset.more).toBe("false");
    // Only then it is invisible.
    expect(fade().className).toContain("data-[more=false]:opacity-0");
    height.mockRestore();
  });

  it("doesn't when all of it shows", async () => {
    vi.spyOn(Element.prototype, "scrollHeight", "get").mockReturnValue(300);
    await openEditor();
    expect(fade().dataset.more).toBe("false");
  });
});
