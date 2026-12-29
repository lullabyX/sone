import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  screen,
  within,
} from "@testing-library/react";
import { createStore } from "jotai";
import { createRef } from "react";
import { invoke } from "@tauri-apps/api/core";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/app", () => ({
  getVersion: vi.fn(() => Promise.resolve("1.2.3")),
}));
vi.mock("../../hooks/useAuth", () => {
  const auth = { userName: "Ann", logout: vi.fn() };
  return { useAuth: () => auth };
});

import type { EqState, OutputView } from "../../api/equalizer";
import { castTargetAtom } from "../../atoms/cast";
import { receiveEqStateAtom } from "../../atoms/equalizer";
import { bitPerfectAtom, exclusiveModeAtom } from "../../atoms/playback";
import { currentVideoAtom } from "../../atoms/video";
import i18n from "../../i18n";
import { presetDetail } from "../equalizer/eqText";
import PresetRow from "../equalizer/PresetRow";
import {
  CORRECTION,
  eqState,
  headphones,
  outputView,
  ownPreset,
} from "../equalizer/testState";
import TvMenuHost, { type TvMenuHostHandle } from "./TvMenuHost";
import TvSettings from "./TvSettings";
import { mockInvoke, renderTv, setupTvTest, stubLayout } from "./tvTestUtils";

setupTvTest();

const DEVICE = {
  id: "d1",
  name: "Living Room",
  model: null,
  host: "192.168.1.20",
  port: 8009,
};
const HD650 = headphones();
const LATE = ownPreset();
const PRESETS = [HD650, LATE];
const SPEAKERS = outputView({ key: "pci:0/0", name: "Speakers" });
const unknown = outputView({ key: "", name: "", on: false });
const moved = { tasteMoved: true, taste: [2, 0, 0, 0, 0] as const };
const on = (over: Partial<OutputView> = {}): Partial<EqState> => ({
  presets: PRESETS,
  current: outputView(over),
});

/** What the backend does besides answering. */
let backend: Record<string, (args: Record<string, unknown>) => unknown>;
beforeEach(() => {
  backend = {};
  return stubLayout();
});

/** The settings with the real menu. */
function setup(state: Partial<EqState> | null = {}, store = createStore()) {
  let rev = 0;
  const receives = (over: Partial<EqState>) =>
    act(async () =>
      store.set(receiveEqStateAtom, eqState({ rev: ++rev, ...over })),
    );
  if (state) store.set(receiveEqStateAtom, eqState({ rev: ++rev, ...state }));
  const answer =
    (cmd: string, value: unknown) => (args: Record<string, unknown>) =>
      backend[cmd] ? backend[cmd](args) : value;
  mockInvoke({
    get_gapless_supported: () => false,
    list_audio_devices: () => [],
    set_exclusive_device: () => undefined,
    eq_set_on: answer("eq_set_on", null),
    eq_resume_preset: answer("eq_resume_preset", null),
    eq_use_preset: answer("eq_use_preset", 7),
    eq_reset_taste: answer("eq_reset_taste", 8),
    eq_toggle: answer("eq_toggle", "off"),
    eq_get_state: answer("eq_get_state", eqState({ rev: 0 })),
  });
  const menu = createRef<TvMenuHostHandle>();
  const { container } = renderTv(
    <>
      <TvSettings />
      <TvMenuHost
        ref={menu}
        onNavigate={() => {}}
        onPlayed={() => {}}
        onPrompt={async () => null}
        onPlaylistDeleted={() => {}}
      />
    </>,
    { store, nav: { openMenu: (spec) => menu.current?.open(spec) } },
  );
  return {
    store,
    receives,
    container,
    back: () => act(() => menu.current!.back()),
  };
}

const output = () =>
  screen.getByRole("heading", { name: "Output" }).closest("section")!;
const find = (name: RegExp) => within(output()).queryByRole("button", { name });
const row = (name: RegExp) => within(output()).getByRole("button", { name });
const eqRow = () => row(/^Equalizer/);
const presetRow = () => row(/^Preset/);
const isOn = () => within(eqRow()).getByRole("switch").ariaChecked === "true";
const press = (el: HTMLElement) =>
  act(async () => {
    el.focus();
    fireEvent.click(el);
  });
/** None in a menu that is only sliding out. */
const entries = () => {
  const menu = screen.queryByRole("menu");
  return menu ? within(menu).queryAllByRole("menuitem") : [];
};
const labels = () => entries().map((e) => e.textContent);
const entry = (text: string) =>
  entries().find((e) => e.textContent!.startsWith(text))!;
const isChecked = (e: HTMLElement) => !!e.querySelector(".lucide-check");
const choose = (text: string) => press(entry(text));
const resumed = (id: string | null, output = "usb:dac") => [
  "eq_resume_preset",
  { output, id },
];
const calls = () =>
  vi.mocked(invoke).mock.calls.map(([cmd, args]) => [cmd, args]);
const asked = () => calls().filter(([cmd]) => cmd === "eq_get_state");
const sent = () =>
  calls().filter(
    ([cmd]) => `${cmd}`.startsWith("eq_") && cmd !== "eq_get_state",
  );
const messages = () =>
  [...document.querySelectorAll(".sone-toasts span")].map((e) => e.textContent);
const later = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));

describe("the equalizer row on TV", () => {
  it("is under Output, for the output playing now", () => {
    setup(on({ on: false }));
    expect(eqRow().textContent).toBe("EqualizeriFi Zen DAC");
    expect(isOn()).toBe(false);
  });

  it("switches that output and says so", async () => {
    const { receives } = setup(on());
    await press(eqRow());
    expect(sent()).toEqual([["eq_set_on", { output: "usb:dac", on: false }]]);
    expect(messages()).toEqual(["Equalizer off"]);
    await receives(on({ on: false }));
    expect(isOn()).toBe(false);
    await press(eqRow());
    expect(sent()[1]).toEqual(["eq_set_on", { output: "usb:dac", on: true }]);
    expect(messages()).toEqual(["Equalizer on"]);
  });

  it("says only the error if that fails", async () => {
    setup(on());
    backend.eq_set_on = () => {
      throw { kind: "noOutput" };
    };
    await press(eqRow());
    expect(messages()).toEqual(["SONE can't tell which output is in use"]);
  });

  it("starts with the next track after bit-perfect", async () => {
    const { receives } = setup({ ...on(), status: "afterTrack" });
    expect(eqRow().textContent).toBe(
      "EqualizeriFi Zen DAC · Starts with the next track",
    );
    // Nothing starts then.
    await receives({ ...on({ on: false }), status: "afterTrack" });
    expect(eqRow().textContent).toBe("EqualizeriFi Zen DAC");
    await press(eqRow());
    expect(messages()).toEqual(["Equalizer on — starts with the next track"]);
  });

  it("says that video keeps its sound", () => {
    const store = createStore();
    store.set(currentVideoAtom, { id: 1 } as never);
    setup(on(), store);
    expect(eqRow().textContent).toBe(
      "EqualizeriFi Zen DAC · The equalizer doesn't change video sound",
    );
  });

  it("translates an output without a name", async () => {
    setup(on({ key: "default", name: "" }));
    expect(eqRow().textContent).toBe("EqualizerDefault output");
  });

  it("isn't for an output SONE doesn't recognize", async () => {
    const lost = { ...unknown, name: "hw:4,0" };
    const { receives } = setup({ presets: PRESETS, current: lost });
    const isOff = () => {
      for (const r of [eqRow(), presetRow()]) {
        expect(r.hasAttribute("disabled")).toBe(true);
        expect(r.textContent).toContain(
          "SONE doesn't recognize this output, so the equalizer isn't available",
        );
      }
      expect(isOn()).toBe(false);
    };
    isOff();
    // Not the one still playing either.
    await receives({ ...on(), next: lost });
    isOff();
    await press(eqRow());
    expect(sent()).toEqual([]);
  });
});

describe("the preset row on TV", () => {
  it("names the preset and the changes", async () => {
    const { receives } = setup(on());
    expect(presetRow().textContent).toBe("PresetNo preset");
    await receives(on(moved as never));
    expect(presetRow().textContent).toBe("PresetNo preset, with your changes");
    await receives(on({ preset: HD650.id }));
    expect(presetRow().textContent).toBe("PresetSennheiser HD 650");
    await receives(on({ preset: HD650.id, ...moved } as never));
    expect(presetRow().textContent).toBe(
      "PresetSennheiser HD 650, with your changes",
    );
    const mine = ownPreset({ name: "", unnamed: "myPreset" });
    await receives({ ...on({ preset: mine.id }), presets: [mine] });
    expect(presetRow().textContent).toBe("PresetMy preset");
  });

  it("opens the list on the one in use", async () => {
    setup(on({ preset: LATE.id }));
    await press(presetRow());
    const menu = screen.getByRole("menu", { name: "Preset" });
    expect(menu.textContent).toContain("iFi Zen DAC");
    expect(entries()).toHaveLength(3);
    expect(entries().map(isChecked)).toEqual([false, false, true]);
    expect(document.activeElement).toBe(entry("Late nights"));
    // Between "No preset" and the first one, and never focused.
    const heading = within(menu).getByText("Your presets");
    expect(heading.closest("[data-tv-focusable]")).toBeNull();
    expect(heading.previousElementSibling).toBe(entry("No preset"));
    expect(heading.nextElementSibling).toBe(entry("Sennheiser HD 650"));
  });

  it("checks and focuses No preset without one", async () => {
    setup(on());
    await press(presetRow());
    expect(entries().map(isChecked)).toEqual([true, false, false]);
    expect(document.activeElement).toBe(entry("No preset"));
  });

  it("chooses one, closes and says what is on", async () => {
    setup(on());
    await press(presetRow());
    await choose("Late nights");
    expect(sent()).toEqual([
      ["eq_use_preset", { output: "usb:dac", id: LATE.id }],
    ]);
    expect(entries()).toEqual([]);
    expect(document.activeElement).toBe(presetRow());
    expect(messages()).toEqual(["Preset on: Late nights"]);
  });

  it("chooses none", async () => {
    setup(on({ preset: LATE.id }));
    await press(presetRow());
    await choose("No preset");
    expect(sent()).toEqual([
      ["eq_use_preset", { output: "usb:dac", id: null }],
    ]);
    expect(messages()).toEqual(["No preset"]);
  });

  it("changes nothing on Back", async () => {
    const { back } = setup(on());
    await press(presetRow());
    back();
    expect(entries()).toEqual([]);
    expect(document.activeElement).toBe(presetRow());
    expect(sent()).toEqual([]);
    expect(messages()).toEqual([]);
  });

  it("says only the error if choosing fails", async () => {
    setup(on());
    backend.eq_use_preset = () => {
      throw { kind: "unknownPreset" };
    };
    await press(presetRow());
    await choose("Late nights");
    expect(messages()).toHaveLength(1);
    expect(messages()[0]).not.toContain("Preset on");
  });

  it("says when a chosen one starts later", async () => {
    setup({ ...on(), status: "afterTrack" });
    await press(presetRow());
    await choose("Late nights");
    expect(messages()).toEqual([
      "Preset on: Late nights — starts with the next track",
    ]);
  });

  it("leaves out what is only being tried, unless it is in use", async () => {
    const tried = headphones({ id: "autoeq:a", name: "Tried", trial: true });
    const presets = [...PRESETS, tried];
    const { back, receives } = setup({ ...on(), presets });
    await press(presetRow());
    expect(labels().join()).not.toContain("Tried");
    back();
    await receives({ ...on({ preset: tried.id }), presets });
    await press(presetRow());
    expect(isChecked(entry("Tried"))).toBe(true);
  });

  it("tells two with the same name apart as the desktop does", async () => {
    const autoEq = { maker: "AutoEq", link: null, viaOpra: false };
    const all = [
      HD650,
      headphones({
        id: "autoeq:hd650",
        version: "crinacle • GRAS 43AG-7",
        credit: { ...autoEq, measuredBy: "crinacle" },
      }),
      headphones({ id: "edited", original: [] }),
      headphones({ id: "own:2", kind: "own", basedOn: "HD 650" }),
      headphones({
        id: "own:3",
        kind: "own",
        basedOn: "HD 650",
        credit: { ...autoEq, measuredBy: "crinacle" },
      }),
      ownPreset({ basedOn: "HD 650", bands: CORRECTION }),
      LATE,
    ];
    expect(presetDetail(HD650)).toBe(
      "Harman Target · Preset by oratory1990 via OPRA",
    );
    expect(new Set(all.map(presetDetail)).size).toBe(all.length);
    try {
      for (const lang of ["en", "de"]) {
        await act(() => i18n.changeLanguage(lang));
        for (const preset of all) {
          renderTv(
            <PresetRow
              preset={preset}
              hasNamesake={false}
              isInUse={false}
              option={{ id: "x", isActive: false }}
              onPick={() => {}}
              isNaming={false}
              onNaming={() => {}}
            />,
          );
          expect(
            document.getElementById(
              screen.getByRole("option").getAttribute("aria-describedby")!,
            )!.textContent,
          ).toBe(presetDetail(preset));
          cleanup();
        }
      }
    } finally {
      await act(() => i18n.changeLanguage("en"));
    }
    setup({ ...on(), presets: all.slice(0, 2) });
    await press(presetRow());
    expect(labels().slice(1)).toEqual(
      all.slice(0, 2).map((p) => `Sennheiser HD 650${presetDetail(p)}`),
    );
  });

  it("shows names as plain text", async () => {
    const name = "<b>{{x}}</b> $t(common:cancel) " + "w".repeat(70);
    const wild = ownPreset({ name });
    const { receives } = setup({
      ...on({ name, preset: wild.id }),
      presets: [wild],
    });
    expect(eqRow().textContent).toBe(`Equalizer${name}`);
    expect(presetRow().textContent).toBe(`Preset${name}`);
    await receives({ ...on(), presets: [wild] });
    await press(presetRow());
    await choose(name);
    expect(messages()).toEqual([`Preset on: ${name}`]);
  });
});

describe("choosing a preset with moved dots on TV", () => {
  const OTHER = ownPreset({
    id: "own:2",
    name: "Morning",
    taste: [0, 1, 0, 0, 0],
  });
  const presets = [...PRESETS, OTHER];
  const withDots = (preset: string | null, over: Partial<OutputView> = {}) => ({
    presets,
    current: outputView({ ...moved, taste: [2, 0, 0, 0, 0], preset, ...over }),
  });

  it.each([
    ["an own one", LATE.id, "Late nights"],
    ["headphones", HD650.id, "Sennheiser HD 650"],
    ["none", null, "No preset"],
  ])("leaves %s as it is if it is in use", async (_, preset, name) => {
    setup(withDots(preset));
    await press(presetRow());
    expect(document.activeElement).toBe(entry(name));
    await choose(name);
    expect(entries()).toEqual([]);
    expect(document.activeElement).toBe(presetRow());
    // It is a choice nevertheless, newer than one that still downloads.
    expect(sent()).toEqual([resumed(preset)]);
    expect(messages()).toEqual([]);
  });

  it.each([
    ["an own one", LATE.id, "Late nights"],
    ["headphones", HD650.id, "Sennheiser HD 650"],
  ])("switches on with %s in use, dots kept", async (_, preset, name) => {
    vi.useFakeTimers();
    const { receives } = setup(withDots(preset, { on: false }));
    await press(presetRow());
    await choose(name);
    expect(entries()).toEqual([]);
    expect(document.activeElement).toBe(presetRow());
    expect(sent()).toEqual([resumed(preset)]);
    expect(messages()).toEqual([`Preset on: ${name}`]);

    // Switched off or on while the menu is open.
    await receives(withDots(preset));
    await press(presetRow());
    await receives(withDots(preset, { on: false }));
    await later(3000);
    await choose(name);
    expect(sent()).toEqual([resumed(preset), resumed(preset)]);
    expect(messages()).toEqual([`Preset on: ${name}`]);
    await press(presetRow());
    await receives(withDots(preset));
    await later(3000);
    await choose(name);
    expect(sent()).toHaveLength(3);
    expect(messages()).toEqual([]);
  });

  it("says so if another one came while the menu was open", async () => {
    const { receives } = setup(withDots(LATE.id));
    await press(presetRow());
    await receives(withDots(HD650.id));
    await choose("Late nights");
    expect(sent()).toEqual([resumed(LATE.id)]);
    expect(messages()).toEqual(["Preset on: Late nights"]);
  });

  it("stays off with none in use", async () => {
    setup(withDots(null, { on: false }));
    await press(presetRow());
    await choose("No preset");
    expect(entries()).toEqual([]);
    expect(sent()).toEqual([resumed(null)]);
    expect(messages()).toEqual([]);
  });

  it("switches on the output that the menu names", async () => {
    const off = withDots(LATE.id, { on: false });
    const next = { ...off.current, key: SPEAKERS.key, name: SPEAKERS.name };
    const { receives } = setup({ ...off, next });
    await press(presetRow());
    await choose("Late nights");
    expect(messages()).toEqual([
      "Preset on: Late nights — starts with the next track",
    ]);
    await receives(off);
    await press(presetRow());
    await receives({ ...on(), current: SPEAKERS });
    await choose("Late nights");
    expect(sent()).toEqual([resumed(LATE.id, "pci:0/0"), resumed(LATE.id)]);
    expect(messages()).toEqual([
      "Saved for iFi Zen DAC. SONE now plays on Speakers.",
    ]);
  });

  it("says nothing if switching on fails", async () => {
    backend.eq_resume_preset = () => Promise.reject({ kind: "noOutput" });
    setup(withDots(LATE.id, { on: false }));
    await press(presetRow());
    await choose("Late nights");
    expect(messages()).not.toContain("Preset on: Late nights");
  });

  it.each([
    ["another own one", LATE.id, "Morning", OTHER.id, "Preset on: Morning"],
    ["an own one after none", null, "Morning", OTHER.id, "Preset on: Morning"],
    [
      "an own one after headphones",
      HD650.id,
      "Morning",
      OTHER.id,
      "Preset on: Morning",
    ],
    ["none after an own one", LATE.id, "No preset", null, "No preset"],
  ])("asks before %s", async (_, preset, name, id, message) => {
    const { back } = setup(withDots(preset));
    await press(presetRow());
    await choose(name);
    expect(screen.getByRole("menu").textContent).toContain(
      "Discard your changes?This can't be undone.",
    );
    expect(document.activeElement).toBe(entry("Cancel"));
    back();
    expect(document.activeElement).toBe(entry(name));
    await choose(name);
    await choose("Cancel");
    expect(entries()).toEqual([]);
    expect(sent()).toEqual([]);

    await press(presetRow());
    await choose(name);
    await choose("Discard my changes");
    expect(sent()).toEqual([["eq_use_preset", { output: "usb:dac", id }]]);
    expect(messages()).toEqual([message]);
    expect(document.activeElement).toBe(presetRow());
  });

  it.each([
    ["headphones keep them", withDots(LATE.id), "Sennheiser HD 650"],
    ["none after headphones keeps them", withDots(HD650.id), "No preset"],
    ["none were moved", { presets, ...on({ preset: LATE.id }) }, "No preset"],
    ["none were moved", { ...on({ preset: LATE.id }), presets }, "Morning"],
    [
      "the new one has the same",
      withDots(LATE.id, { taste: [0, 1, 0, 0, 0] }),
      "Morning",
    ],
  ])("doesn't ask if %s", async (_, state, name) => {
    setup(state);
    await press(presetRow());
    await choose(name);
    expect(sent()).toHaveLength(1);
    expect(entries()).toEqual([]);
  });
});

describe("resetting the changes on TV", () => {
  it("is offered only for moved dots", async () => {
    const { back, receives } = setup(on());
    await press(presetRow());
    expect(entry("Reset my changes")).toBeUndefined();
    back();
    await receives(on(moved as never));
    await press(presetRow());
    expect(entry("Reset my changes")).toBeTruthy();
    expect(document.activeElement).toBe(entry("No preset"));
  });

  it("asks first, as it can't be undone here", async () => {
    const { back } = setup(on(moved as never));
    await press(presetRow());
    await choose("Reset my changes");
    expect(labels()).toEqual(["Cancel", "Reset my changes"]);
    expect(document.activeElement).toBe(entry("Cancel"));
    expect(sent()).toEqual([]);
    back();
    expect(document.activeElement).toBe(entry("Reset my changes"));
    await choose("Reset my changes");
    await choose("Reset my changes");
    expect(sent()).toEqual([["eq_reset_taste", { output: "usb:dac" }]]);
    expect(messages()).toEqual(["Changes reset"]);
    expect(entries()).toEqual([]);
    expect(document.activeElement).toBe(presetRow());
  });
});

describe("without a preset to choose on TV", () => {
  const HINT = "Choose headphones or make a preset in the desktop view first";

  it("says where to get one", () => {
    setup();
    expect(find(/^Preset/)).toBeNull();
    expect(within(output()).getByText(HINT)).toBeTruthy();
  });

  it("still resets moved dots, and keeps the focus after that", async () => {
    const { receives } = setup({ current: outputView(moved as never) });
    expect(presetRow().textContent).toBe("PresetNo preset, with your changes");
    await press(presetRow());
    expect(labels()).toEqual(["Reset my changes", "No preset", HINT]);
    await choose("Reset my changes");
    await choose("Reset my changes");
    await receives({});
    expect(presetRow().textContent).toBe(`Preset${HINT}`);
    expect(document.activeElement).toBe(presetRow());
  });
});

describe("another output on TV", () => {
  it("is for the one waiting for the next track", async () => {
    const next = outputView({ ...SPEAKERS, on: false, preset: LATE.id });
    setup({ ...on({ preset: HD650.id }), next });
    expect(eqRow().textContent).toBe(
      "EqualizerSpeakers starts with the next track",
    );
    expect(isOn()).toBe(false);
    expect(presetRow().textContent).toBe("PresetLate nights · Speakers");
    await press(eqRow());
    expect(messages()).toEqual(["Equalizer on — starts with the next track"]);
    await press(presetRow());
    expect(isChecked(entry("Late nights"))).toBe(true);
    await choose("Sennheiser HD 650");
    expect(sent()).toEqual([
      ["eq_set_on", { output: "pci:0/0", on: true }],
      ["eq_use_preset", { output: "pci:0/0", id: HD650.id }],
    ]);
    expect(messages()).toEqual([
      "Preset on: Sennheiser HD 650 — starts with the next track",
    ]);
  });

  it("says that every change is for the next track", async () => {
    const next = outputView({
      ...SPEAKERS,
      preset: HD650.id,
      ...(moved as never as object),
    });
    setup({ ...on(), next });
    await press(presetRow());
    await choose("Reset my changes");
    await choose("Reset my changes");
    expect(sent()).toEqual([["eq_reset_taste", { output: "pci:0/0" }]]);
    expect(messages()).toEqual(["Changes reset — from the next track"]);
    await press(presetRow());
    await choose("No preset");
    expect(messages()).toEqual(["No preset — from the next track"]);
    await press(eqRow());
    expect(messages()).toEqual(["Equalizer off — from the next track"]);
  });

  it("is named if the one the menu names isn't the row's any more", async () => {
    const { receives } = setup(on({ preset: HD650.id }));
    const SAVED = "Saved for iFi Zen DAC.";
    await press(presetRow());
    await receives({ ...on(), next: SPEAKERS });
    await choose("No preset");
    expect(sent()).toEqual([
      ["eq_use_preset", { output: "usb:dac", id: null }],
    ]);
    expect(messages()).toEqual([SAVED]);

    await receives(on({ preset: HD650.id }));
    await press(presetRow());
    await receives({ presets: PRESETS, current: unknown });
    await choose("Late nights");
    expect(messages()).toEqual([SAVED]);

    await receives(on());
    await press(presetRow());
    await receives({
      presets: PRESETS,
      current: { ...unknown, name: "hw:4,0" },
    });
    await choose("Late nights");
    expect(messages()).toEqual([SAVED]);
  });

  it("is said to play now if the one waiting was given up", async () => {
    const { receives } = setup({ ...on(), next: SPEAKERS });
    await press(presetRow());
    await receives(on());
    await choose("Late nights");
    expect(messages()).toEqual([
      "Saved for Speakers. SONE now plays on iFi Zen DAC.",
    ]);
  });

  it("doesn't get what was chosen for the one before", async () => {
    const { receives } = setup(on(moved as never));
    const MOVED = "Saved for iFi Zen DAC. SONE now plays on Speakers.";
    await press(presetRow());
    await receives({ presets: PRESETS, current: SPEAKERS });
    expect(screen.getByRole("menu").textContent).toContain("iFi Zen DAC");
    await choose("Late nights");
    await choose("Discard my changes");
    expect(sent()).toEqual([
      ["eq_use_preset", { output: "usb:dac", id: LATE.id }],
    ]);
    expect(messages()).toEqual([MOVED]);

    await receives(on(moved as never));
    await press(presetRow());
    await choose("Reset my changes");
    await receives({ presets: PRESETS, current: SPEAKERS });
    await choose("Reset my changes");
    expect(sent()[1]).toEqual(["eq_reset_taste", { output: "usb:dac" }]);
    expect(messages()).toEqual([MOVED]);
  });

  it("is still the same one when its track starts", async () => {
    const { receives } = setup({ ...on(), next: SPEAKERS });
    await press(presetRow());
    await receives({ presets: PRESETS, current: SPEAKERS });
    await choose("Late nights");
    expect(messages()).toEqual(["Preset on: Late nights"]);
  });
});

describe("bit-perfect on TV", () => {
  const NOT = "Not available in bit-perfect mode";

  it.each([
    ["the backend says so", { status: "bitPerfect" as const }, false],
    ["it was just switched on", {}, true],
  ])("disables both rows once %s", async (_, state, isSet) => {
    const store = createStore();
    store.set(exclusiveModeAtom, true);
    store.set(bitPerfectAtom, isSet);
    setup({ ...on({ preset: LATE.id }), ...state }, store);
    expect(eqRow().textContent).toBe(`Equalizer${NOT}`);
    expect(presetRow().textContent).toBe(`Preset${NOT}`);
    for (const r of [eqRow(), presetRow()]) {
      expect(r.hasAttribute("disabled")).toBe(true);
      await press(r);
    }
    expect(sent()).toEqual([]);
    expect(entries()).toEqual([]);
    expect(messages()).toEqual([]);
  });

  it("disables them with an empty list too", () => {
    setup({ status: "bitPerfect", current: unknown });
    expect(eqRow().textContent).toBe(`Equalizer${NOT}`);
    expect(presetRow().textContent).toBe(`Preset${NOT}`);
  });

  it.each([
    ["bit-perfect", { ...on(), status: "bitPerfect" as const }],
    [
      "an output it doesn't recognize",
      { presets: PRESETS, current: { ...unknown, name: "hw:4,0" } },
    ],
  ])("keeps the focus when %s comes", async (_, state) => {
    const { receives, back } = setup(on());
    const isInert = (r: HTMLElement) => {
      expect(document.activeElement).toBe(r);
      expect(r.ariaDisabled).toBe("true");
      expect(r.hasAttribute("disabled")).toBe(false);
    };
    // Under the focus.
    act(() => eqRow().focus());
    await receives(state);
    isInert(eqRow());
    await press(eqRow());
    expect(sent()).toEqual([]);
    expect(messages()).toEqual([]);
    // Once left it is passed over again.
    act(() => row(/^Exclusive/).focus());
    expect(eqRow().hasAttribute("disabled")).toBe(true);

    // Under its menu.
    await receives(on());
    await press(presetRow());
    await receives(state);
    back();
    isInert(presetRow());
    await receives(on());
    expect(presetRow().ariaDisabled).toBeNull();
    expect(document.activeElement).toBe(presetRow());
  });

  it("takes nothing from a list opened before", async () => {
    const { receives } = setup(on());
    await press(presetRow());
    await receives({ ...on(), status: "bitPerfect" });
    await choose("Late nights");
    expect(sent()).toEqual([]);
    expect(messages()).toEqual([
      "The equalizer isn't available in bit-perfect mode",
    ]);
  });
});

describe("casting on TV", () => {
  const NOT = "Not used while casting";

  it.each([
    ["on this output", {}, false],
    ["with bit-perfect on", { status: "bitPerfect" as const }, true],
  ])("disables both rows %s", async (_, state, isSet) => {
    const store = createStore();
    store.set(exclusiveModeAtom, isSet);
    store.set(bitPerfectAtom, isSet);
    store.set(castTargetAtom, DEVICE);
    setup({ ...on({ preset: LATE.id }), ...state }, store);
    expect(eqRow().textContent).toBe(`Equalizer${NOT}`);
    expect(presetRow().textContent).toBe(`Preset${NOT}`);
    for (const r of [eqRow(), presetRow()]) {
      expect(r.hasAttribute("disabled")).toBe(true);
      await press(r);
    }
    expect(sent()).toEqual([]);
    expect(entries()).toEqual([]);
    expect(messages()).toEqual([]);
  });

  it("takes nothing from a list opened before", async () => {
    const { store } = setup(on());
    await press(presetRow());
    act(() => store.set(castTargetAtom, DEVICE));
    await choose("Late nights");
    expect(sent()).toEqual([]);
    expect(messages()).toEqual(["The equalizer is not used while casting"]);
  });
});

describe("an output that is known already", () => {
  it("can have changed while SONE was paused, so it is asked for", async () => {
    let state = eqState({ rev: 9, ...on() });
    backend.eq_get_state = () => state;
    setup(on());
    expect(asked()).toEqual([["eq_get_state", { watch: true }]]);
    state = eqState({ rev: 10, presets: PRESETS, current: SPEAKERS });
    await act(async () => {
      window.dispatchEvent(new Event("focus"));
    });
    expect(asked()).toHaveLength(2);
    expect(eqRow().textContent).toContain("Speakers");
    await press(eqRow());
    expect(sent()).toEqual([
      ["eq_set_on", { output: SPEAKERS.key, on: false }],
    ]);
  });
});

describe("a file that couldn't be read", () => {
  const SAYS =
    "SONE can't read the file with your presets. The file is kept. Changes made now last only until SONE closes.";
  const problem: Partial<EqState> = { fileProblem: { kind: "unreadable" } };

  it("is told once, when the rows are there", async () => {
    const { store } = setup({ current: unknown, ...problem });
    expect(messages()).toEqual([SAYS]);
    cleanup();
    setup(null, store);
    expect(messages()).toEqual([]);
  });
});

describe("the first use on TV", () => {
  const found = { current: outputView() };

  it("starts nothing just because the settings are open", async () => {
    setup({ current: unknown });
    await act(async () => {
      window.dispatchEvent(new Event("focus"));
    });
    expect([...asked(), ...sent()]).toEqual([]);
    expect(eqRow().textContent).toBe("Equalizer");
    // As a new output has it.
    expect(isOn()).toBe(true);
  });

  it("reads the same before the first state", () => {
    setup(null);
    expect(eqRow().textContent).toBe("Equalizer");
    expect(isOn()).toBe(true);
  });

  it("finds the output with the first press on the switch", async () => {
    const { receives } = setup({ current: unknown });
    let answers = 0;
    backend.eq_toggle = () => {
      if (++answers === 1) throw { kind: "noOutput" };
      return "off";
    };
    await press(eqRow());
    expect(messages()).toEqual([]);
    await receives(found);
    expect(sent().map(([cmd]) => cmd)).toEqual(["eq_toggle", "eq_toggle"]);
    expect(messages()).toEqual(["Equalizer off"]);
  });

  it("finds it for the list", async () => {
    const { receives } = setup({ current: unknown, presets: PRESETS });
    await press(presetRow());
    expect(asked()).toEqual([["eq_get_state", { watch: true }]]);
    expect(entries()).toEqual([]);
    await receives({ ...found, presets: PRESETS });
    await choose("Late nights");
    expect(sent()[0]).toEqual([
      "eq_use_preset",
      { output: "usb:dac", id: LATE.id },
    ]);
  });

  it("opens no list for someone who moved on", async () => {
    const { receives } = setup({ current: unknown, presets: PRESETS });
    await press(presetRow());
    act(() => eqRow().focus());
    await receives({ ...found, presets: PRESETS });
    expect(entries()).toEqual([]);
  });

  const NONE = "SONE can't tell which output is in use";

  it("searches once however often it is pressed", async () => {
    vi.useFakeTimers();
    const { receives } = setup({ current: unknown, presets: PRESETS });
    for (let i = 0; i < 3; i++) await press(presetRow());
    await later(2100);
    expect(asked()).toHaveLength(1);
    expect(messages()).toEqual([NONE]);

    // It can be tried again.
    await press(presetRow());
    await receives({ ...found, presets: PRESETS });
    expect(entries()).toHaveLength(3);
  });

  it("shares the search with the switch", async () => {
    vi.useFakeTimers();
    setup({ current: unknown, presets: PRESETS });
    backend.eq_toggle = () => {
      throw { kind: "noOutput" };
    };
    await press(presetRow());
    await later(1000);
    await press(eqRow());
    await later(1100);
    expect(messages()).toEqual([NONE]);
    await later(3000);
    expect(messages()).toEqual([]);
  });

  it("says it once if the list is asked for after the switch", async () => {
    vi.useFakeTimers();
    setup({ current: unknown, presets: PRESETS });
    backend.eq_toggle = () => {
      throw { kind: "noOutput" };
    };
    await press(eqRow());
    await later(1000);
    await press(presetRow());
    await later(1100);
    expect(messages()).toEqual([NONE]);
  });

  it("says nothing about the switch to someone who moved on", async () => {
    vi.useFakeTimers();
    setup({ current: unknown, presets: PRESETS });
    backend.eq_toggle = () => {
      throw { kind: "noOutput" };
    };
    await press(eqRow());
    act(() => presetRow().focus());
    await later(2100);
    expect(messages()).toEqual([]);
  });

  it("says nothing to someone who moved on", async () => {
    vi.useFakeTimers();
    setup({ current: unknown, presets: PRESETS });
    await press(presetRow());
    act(() => eqRow().focus());
    await later(2100);
    expect(messages()).toEqual([]);
  });

  it("says so if there is none", async () => {
    vi.useFakeTimers();
    setup({ current: unknown, presets: PRESETS });
    await press(presetRow());
    await later(2100);
    expect(messages()).toEqual([NONE]);
    expect(entries()).toEqual([]);
  });
});
