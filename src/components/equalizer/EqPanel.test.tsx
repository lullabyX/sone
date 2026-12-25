import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { Profiler } from "react";
import { Provider, createStore } from "jotai";
import { invoke } from "@tauri-apps/api/core";

vi.mock("@tauri-apps/api/core", async (original) => ({
  ...(await original<object>()),
  invoke: vi.fn(),
}));
vi.mock("@tauri-apps/api/event", async (original) => ({
  ...(await original<object>()),
  listen: () => Promise.resolve(() => {}),
}));

import type { EqState, OutputView } from "../../api/equalizer";
import { castTargetAtom } from "../../atoms/cast";
import {
  eqStateAtom,
  eqWindowAtom,
  receiveEqStateAtom,
} from "../../atoms/equalizer";
import {
  bitPerfectAtom,
  isPlayingAtom,
  volumeAtom,
} from "../../atoms/playback";
import { currentVideoAtom } from "../../atoms/video";
import { ToastProvider } from "../../contexts/ToastContext";
import { useShortcuts } from "../../hooks/useShortcuts";
import { DISMISS_PRIORITY, registerDismissable } from "../../lib/dismissStack";
import type { TidalVideo } from "../../types";
import PlayerBar from "../PlayerBar";
import { eqState, headphones, outputView, ownPreset } from "./testState";

const DEVICE = {
  id: "d1",
  name: "Living Room",
  model: null,
  host: "192.168.1.20",
  port: 8009,
};

let backend: EqState;
let sent: [string, unknown][];
let answers: Record<string, unknown>;
/** React commits in the player bar and the panel. */
let commits: number;
const offs: (() => void)[] = [];

beforeEach(() => {
  vi.useFakeTimers();
  sent = [];
  answers = { eq_save_own: "own:9" };
  backend = eqState();
  vi.mocked(invoke).mockImplementation((cmd, args) => {
    if (cmd === "eq_get_state") {
      sent.push([cmd, args]);
      return Promise.resolve(backend);
    }
    if (cmd.startsWith("eq_") || cmd === "set_bit_perfect")
      sent.push([cmd, args]);
    return Promise.resolve(answers[cmd] ?? null);
  });
});
afterEach(() => {
  offs.splice(0).forEach((off) => off());
  cleanup();
  vi.useRealTimers();
});

const playPause = vi.fn();
const volumeUp = vi.fn();
function Shortcuts() {
  useShortcuts({ playPause, volumeUp });
  return null;
}

async function setup(over: Partial<EqState> = {}, isOpen = true) {
  playPause.mockClear();
  volumeUp.mockClear();
  backend = eqState(over);
  const store = createStore();
  store.set(receiveEqStateAtom, backend);
  const app = (
    <Provider store={store}>
      <ToastProvider>
        <Shortcuts />
        <main>elsewhere</main>
        <Profiler id="bar" onRender={() => commits++}>
          <PlayerBar />
        </Profiler>
      </ToastProvider>
    </Provider>
  );
  const view = render(app);
  const becomes = (next: Partial<EqState>) =>
    act(async () => {
      backend = { ...backend, ...next, rev: backend.rev + 1 };
      store.set(receiveEqStateAtom, backend);
    });
  if (isOpen) await click(eqButton());
  commits = 0;
  return { ...view, store, becomes };
}

/** As a browser does it: the focus moves unless mousedown is prevented. */
const click = (el: HTMLElement) =>
  act(async () => {
    fireEvent.pointerDown(el, { pointerId: 1, buttons: 1 });
    if (fireEvent.mouseDown(el)) {
      const target = el.closest<HTMLElement>("button, input, [tabindex]");
      if (target) target.focus();
      else (document.activeElement as HTMLElement).blur();
    }
    fireEvent.pointerUp(el, { pointerId: 1 });
    fireEvent.mouseUp(el);
    fireEvent.click(el, { detail: 1 });
  });
/** Enter or Space on a button. */
const pressKeyOn = (el: HTMLElement) =>
  act(async () => {
    el.focus();
    fireEvent.click(el, { detail: 0 });
  });
const key = (k: string, el: Element = document.activeElement!) =>
  act(
    async () =>
      void fireEvent.keyDown(el, { key: k, code: k === " " ? "Space" : k }),
  );

const eqButton = () => screen.getByRole("button", { name: "Equalizer" });
const panel = () => screen.queryByRole("dialog", { name: "Equalizer" });
const button = (name: string) =>
  within(panel()!).queryByRole("button", { name });
const slider = (name: string) => screen.getByRole("slider", { name });
const dots = () => within(panel()!).queryAllByRole("slider");
const wait = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));
const changes = () => sent.filter(([cmd]) => cmd !== "eq_get_state");
const moved = (over: Partial<OutputView> = {}) =>
  outputView({ taste: [3, 0, 0, 0, 0], tasteMoved: true, ...over });

describe("opening", () => {
  it("asks for the state, and again when the window gets the focus", async () => {
    await setup();
    expect(sent).toEqual([["eq_get_state", { watch: true }]]);
    backend = eqState({ rev: 9, current: outputView({ name: "Speakers" }) });
    await act(async () => void fireEvent.focus(window));
    expect(sent).toHaveLength(2);
    expect(panel()!.textContent).toContain("For Speakers");
  });

  it("doesn't take Space after a click", async () => {
    await setup();
    expect(panel()!.contains(document.activeElement)).toBe(false);
    await key(" ");
    expect(playPause).toHaveBeenCalledTimes(1);
  });

  it("puts the focus inside when done with the keyboard", async () => {
    await setup({}, false);
    await pressKeyOn(eqButton());
    expect(document.activeElement).toBe(screen.getByRole("switch"));
    await key("Escape");
    expect(panel()).toBeNull();
    expect(document.activeElement).toBe(eqButton());
  });
});

describe("closing", () => {
  it("happens with the button, Escape and a click elsewhere", async () => {
    const { store } = await setup();
    await click(eqButton());
    expect(panel()).toBeNull();
    await click(eqButton());
    await key("Escape");
    expect(panel()).toBeNull();
    await click(eqButton());
    await click(screen.getByText("elsewhere"));
    expect(panel()).toBeNull();
    expect(store.get(eqWindowAtom)).toBe("closed");
  });

  it("doesn't happen with a click in the panel, the player bar, its menus or a toast", async () => {
    await setup({ current: moved() });
    answers.eq_reset_taste = 7;
    await click(panel()!);
    await click(document.querySelector<HTMLElement>(".player-bar")!);
    const menu = document.createElement("div");
    menu.dataset.menuPortal = "true";
    document.body.append(menu);
    await click(menu);
    menu.remove();
    await click(button("Reset my changes")!);
    await click(screen.getByText("Changes reset"));
    expect(panel()).toBeTruthy();
  });

  it.each([
    ["a modal", DISMISS_PRIORITY.modal],
    ["the fullscreen player", DISMISS_PRIORITY.overlay],
  ])("happens when %s opens", async (_, priority) => {
    await setup();
    await act(
      async () => void offs.push(registerDismissable(priority, () => {})),
    );
    expect(panel()).toBeNull();
  });

  it("doesn't happen when a menu opens", async () => {
    await setup();
    await act(
      async () =>
        void offs.push(
          registerDismissable(DISMISS_PRIORITY.contextMenu, () => {}),
        ),
    );
    expect(panel()).toBeTruthy();
  });

  it("happens with the player bar, so it isn't open on the way back from TV mode", async () => {
    const { store, unmount } = await setup();
    unmount();
    expect(store.get(eqWindowAtom)).toBe("closed");
  });
});

describe("Space", () => {
  it("belongs to a button reached with the keyboard", async () => {
    await setup();
    act(() => screen.getByRole("switch").focus());
    await key(" ");
    expect(playPause).not.toHaveBeenCalled();
  });

  it("pauses the music after a click on a button", async () => {
    await setup();
    const toggle = screen.getByRole("switch");
    act(() => toggle.focus());
    await click(toggle);
    expect(changes()).toEqual([
      ["eq_set_on", { output: "usb:dac", on: false }],
    ]);
    await key(" ");
    expect(playPause).toHaveBeenCalledTimes(1);
  });

  it("pauses the music on a dot", async () => {
    await setup();
    act(() => slider("Bass").focus());
    await key(" ");
    expect(playPause).toHaveBeenCalledTimes(1);
  });
});

/** Runs what was done and says whether Space then pauses the music. */
const spacePauses = async () => {
  playPause.mockClear();
  await key(" ");
  return playPause.mock.calls.length === 1;
};
const dragBass = async () => {
  await act(async () => {
    fireEvent.pointerDown(slider("Bass"), {
      pointerId: 1,
      buttons: 1,
      clientY: 100,
    });
    fireEvent.mouseDown(slider("Bass"));
    fireEvent.pointerMove(window, { pointerId: 1, buttons: 1, clientY: 60 });
    fireEvent.pointerUp(window, { pointerId: 1, clientY: 60 });
  });
  await wait(50);
};

describe("Space still pauses after the mouse", () => {
  it("dragged a dot and Escape closed the panel", async () => {
    await setup();
    await dragBass();
    await key("Escape");
    expect(panel()).toBeNull();
    expect(document.activeElement).toBe(document.body);
    expect(await spacePauses()).toBe(true);
  });

  it("dragged a dot in a panel opened with the keyboard", async () => {
    await setup({}, false);
    await pressKeyOn(eqButton());
    await dragBass();
    await key("Escape");
    expect(await spacePauses()).toBe(true);
    expect(panel()).toBeNull();
  });

  it.each<[string, () => Promise<unknown>]>([
    ["Escape", () => key("Escape")],
    ["Cancel", () => click(button("Cancel")!)],
    ["Save", () => click(button("Save")!)],
    [
      "Enter",
      () => act(async () => void fireEvent.submit(screen.getByRole("textbox"))),
    ],
  ])("asked for a name and %s closed the field", async (_, close) => {
    await setup({ current: moved() });
    await click(button("Save as preset")!);
    await close();
    expect(screen.queryByRole("textbox")).toBeNull();
    expect(await spacePauses()).toBe(true);
    expect(screen.queryByRole("textbox")).toBeNull();
    await key("Escape");
    expect(await spacePauses()).toBe(true);
    expect(panel()).toBeNull();
  });

  it("reset the dots", async () => {
    const { becomes } = await setup({ current: moved() });
    answers.eq_reset_taste = 7;
    await click(button("Reset my changes")!);
    await becomes({ current: outputView() });
    await key("Escape");
    expect(await spacePauses()).toBe(true);
    expect(panel()).toBeNull();
  });
});

describe("the keyboard keeps its place", () => {
  it.each(["Escape", "Cancel"])("after %s in the name field", async (how) => {
    await setup({ current: moved() }, false);
    await pressKeyOn(eqButton());
    await pressKeyOn(button("Save as preset")!);
    if (how === "Escape") await key("Escape");
    else await pressKeyOn(button("Cancel")!);
    expect(document.activeElement).toBe(button("Save as preset"));
    await key("Escape");
    expect(document.activeElement).toBe(eqButton());
  });

  it("in the panel after a reset", async () => {
    const { becomes } = await setup({ current: moved() }, false);
    answers.eq_reset_taste = 7;
    await pressKeyOn(eqButton());
    await pressKeyOn(button("Reset my changes")!);
    await becomes({ current: outputView() });
    expect(document.activeElement).toBe(panel());
    await key("Escape");
    expect(document.activeElement).toBe(eqButton());
  });

  it("after Tab in a panel opened with the mouse", async () => {
    await setup();
    await key("Tab");
    act(() => slider("Bass").focus());
    await key("Escape");
    expect(document.activeElement).toBe(eqButton());
  });
});

describe("a drag", () => {
  /** The backend answers each change with a new state, built anew. */
  const answerDrags = (store: Awaited<ReturnType<typeof setup>>["store"]) => {
    const usual = vi.mocked(invoke).getMockImplementation()!;
    vi.mocked(invoke).mockImplementation((cmd, args) => {
      if (cmd === "eq_set_taste") {
        const { taste } = args as { taste: OutputView["taste"] };
        backend = structuredClone({
          ...backend,
          rev: backend.rev + 1,
          quieterDb: Math.max(...taste),
          changing: true,
          canHold: true,
          current: { ...backend.current, taste, tasteMoved: true },
        });
        const state = backend;
        setTimeout(() => act(() => store.set(receiveEqStateAtom, state)), 5);
      }
      return usual(cmd, args);
    });
  };
  const start = () =>
    act(
      async () =>
        void fireEvent.pointerDown(slider("Bass"), {
          pointerId: 1,
          buttons: 1,
          clientY: 200,
        }),
    );
  const moveTo = async (clientY: number) => {
    await act(
      async () =>
        void fireEvent.pointerMove(window, {
          pointerId: 1,
          buttons: 1,
          clientY,
        }),
    );
    // One frame for the curve, one for sending.
    await wait(40);
  };

  it("needs no render per step, while sound and value follow", async () => {
    const { store } = await setup({
      current: outputView({ preset: "opra:hd650" }),
      presets: [headphones()],
      changing: true,
      canHold: true,
      quieterDb: 2,
    });
    answerDrags(store);
    await wait(500);
    const grey = vi.spyOn(
      panel()!.querySelector('[data-line="correction"]')!,
      "setAttribute",
    );
    await start();
    commits = 0;
    const heard = [];
    for (let i = 1; i <= 20; i++) {
      await moveTo(200 - i * 3.5);
      const [, args] = changes().slice(-1)[0];
      heard.push((args as { taste: number[] }).taste[1]);
      expect(Number(slider("Bass").getAttribute("aria-valuenow"))).toBe(
        heard[i - 1],
      );
      if (i === 1) expect(button("Reset my changes")).toBeTruthy();
    }
    expect(new Set(heard).size).toBeGreaterThan(10);
    // Save and Reset appear with the first step.
    expect(commits).toBe(1);
    await act(
      async () =>
        void fireEvent.pointerUp(window, { pointerId: 1, clientY: 130 }),
    );
    await wait(100);
    expect(commits).toBeLessThanOrEqual(4);
    expect(changes().slice(-1)[0][1]).toEqual({
      output: "usb:dac",
      taste: store.get(eqStateAtom)!.current.taste,
    });
    expect(grey).not.toHaveBeenCalled();
    expect(panel()!.textContent).toMatch(/Plays about \d+ dB quieter/);
  });

  it("shows a change of the status at once", async () => {
    const { store, becomes } = await setup();
    answerDrags(store);
    await start();
    await moveTo(150);
    await becomes({ status: "afterTrack" });
    expect(panel()!.textContent).toContain("Starts with the next track");
  });
});

describe("the dots", () => {
  it("move with the arrow keys, not the volume", async () => {
    const { store } = await setup();
    const volume = store.get(volumeAtom);
    act(() => slider("Bass").focus());
    await key("ArrowUp");
    await wait(50);
    expect(changes()).toEqual([
      ["eq_set_taste", { output: "usb:dac", taste: [0, 0.5, 0, 0, 0] }],
    ]);
    expect(volumeUp).not.toHaveBeenCalled();
    expect(store.get(volumeAtom)).toBe(volume);
  });

  it("send nothing to another output that comes during a drag", async () => {
    const { becomes } = await setup();
    fireEvent.pointerDown(slider("Bass"), {
      pointerId: 1,
      buttons: 1,
      clientY: 100,
    });
    fireEvent.pointerMove(window, { pointerId: 1, buttons: 1, clientY: 60 });
    await wait(50);
    expect(changes()).toHaveLength(1);
    await becomes({
      current: outputView({
        key: "speakers",
        name: "Speakers",
        taste: [0, 0, 0, 0, 2],
      }),
    });
    fireEvent.pointerMove(window, { pointerId: 1, buttons: 1, clientY: 0 });
    fireEvent.pointerUp(window, { pointerId: 1, clientY: 0 });
    await wait(100);
    expect(
      changes().filter(
        ([, a]) => (a as { output: string }).output !== "usb:dac",
      ),
    ).toEqual([]);
    expect(slider("Bass").getAttribute("aria-valuenow")).toBe("0");
    expect(slider("Air").getAttribute("aria-valuenow")).toBe("2");
  });

  it("go back with Escape, which doesn't close the panel", async () => {
    await setup();
    fireEvent.pointerDown(slider("Bass"), {
      pointerId: 1,
      buttons: 1,
      clientY: 100,
    });
    fireEvent.pointerMove(window, { pointerId: 1, buttons: 1, clientY: 60 });
    await wait(50);
    await key("Escape");
    await wait(50);
    expect(panel()).toBeTruthy();
    expect(changes().slice(-1)[0]).toEqual([
      "eq_set_taste",
      { output: "usb:dac", taste: [0, 0, 0, 0, 0] },
    ]);
  });
});

describe("what it says", () => {
  const texts = () => panel()!.textContent!;

  it("bit-perfect, with a way out", async () => {
    const { store } = await setup({ status: "bitPerfect" });
    store.set(bitPerfectAtom, true);
    expect(texts()).toContain("Not available in bit-perfect mode");
    expect(dots()).toEqual([]);
    expect(screen.queryByRole("switch")).toBeNull();
    await click(button("Turn off bit-perfect")!);
    expect(sent).toContainEqual(["set_bit_perfect", { enabled: false }]);
    expect(store.get(bitPerfectAtom)).toBe(false);
  });

  it("casting, and presets can still be edited", async () => {
    const { store } = await setup({ quieterDb: 5 });
    expect(texts()).toContain("Plays about 5 dB quieter");
    act(() => store.set(castTargetAtom, DEVICE));
    expect(texts()).toContain("Not used while casting");
    expect(texts()).not.toContain("quieter");
    await click(screen.getByRole("switch"));
    expect(changes()).toEqual([
      ["eq_set_on", { output: "usb:dac", on: false }],
    ]);
    await click(
      screen.getByRole("button", { name: /^Choose your headphones/ }),
    );
    expect(button("Back")).toBeTruthy();
    expect(texts()).toContain("Not used while casting");
    act(() => store.set(castTargetAtom, null));
    expect(texts()).not.toContain("casting");
  });

  it("casting with bit-perfect on, which isn't used either", async () => {
    const { store } = await setup({ status: "bitPerfect" });
    act(() => store.set(castTargetAtom, DEVICE));
    expect(texts()).toContain("Not used while casting");
    expect(button("Turn off bit-perfect")).toBeNull();
    expect(dots()).toHaveLength(5);
    act(() => store.set(castTargetAtom, null));
    expect(texts()).toContain("Not available in bit-perfect mode");
  });

  it("casting while the output isn't recognized", async () => {
    const { store } = await setup({
      current: outputView({ key: "", name: "hw:4,0" }),
    });
    act(() => store.set(castTargetAtom, DEVICE));
    expect(texts()).toContain("Not used while casting");
  });

  it("starts with the next track", async () => {
    const { becomes } = await setup({ status: "afterTrack" });
    expect(texts()).toContain("Starts with the next track");
    await becomes({ status: "ready" });
    expect(texts()).not.toContain("next track");
  });

  it("another output starts with the next track", async () => {
    await setup({
      next: outputView({ key: "b", name: "USB Amp" }),
      quieterDb: 5,
    });
    expect(texts()).toContain("For iFi Zen DAC");
    expect(texts()).toContain("USB Amp starts with the next track");
  });

  it("videos stay as they are", async () => {
    const { store } = await setup();
    act(() => store.set(currentVideoAtom, { id: 1 } as TidalVideo));
    expect(texts()).toContain("The equalizer doesn't change video sound");
  });

  it("outputs can't be told apart", async () => {
    await setup({
      canTellOutputs: false,
      current: outputView({ key: "default", name: "" }),
    });
    expect(texts()).toContain("Default output");
    expect(texts()).toContain("SONE can't tell your outputs apart");
  });

  it("an exclusive device has shared ports", async () => {
    await setup({ sharedPorts: true });
    expect(texts()).toContain("In exclusive mode, this applies to both");
  });

  it.each([
    [0.4, null],
    [0.5, "Plays about 1 dB quieter to avoid distortion"],
    [5.2, "Plays about 5 dB quieter to avoid distortion"],
  ])("%s dB quieter", async (quieterDb, text) => {
    await setup({ quieterDb });
    if (text) expect(texts()).toContain(text);
    else expect(texts()).not.toContain("quieter");
  });

  it("nothing technical while the output isn't known", async () => {
    const unknown = outputView({ key: "", name: "" });
    const { becomes } = await setup({ current: unknown });
    // The answer usually takes less, so nothing flashes.
    expect(panel()).toBeNull();
    await wait(500);
    expect(texts()).toContain("SONE can't tell which output is in use");
    expect(screen.queryByRole("switch")).toBeNull();
    expect(dots()).toEqual([]);
    await becomes({ current: { ...unknown, name: "hw:3,0" } });
    expect(texts()).toContain("SONE doesn't recognize this output");
    await becomes({ current: outputView() });
    expect(dots()).toHaveLength(5);
  });
});

describe("switched off", () => {
  it("keeps the dots still and the switch working", async () => {
    await setup({ current: moved({ on: false }), presets: [headphones()] });
    expect(screen.getByRole("switch").getAttribute("aria-checked")).toBe(
      "false",
    );
    expect(slider("Bass").getAttribute("aria-disabled")).toBe("true");
    await click(screen.getByRole("switch"));
    expect(changes()).toEqual([["eq_set_on", { output: "usb:dac", on: true }]]);
  });
});

describe("the preset", () => {
  it("shows name, version and credit", async () => {
    await setup({
      current: outputView({ preset: "opra:hd650" }),
      presets: [headphones()],
    });
    const text = panel()!.textContent;
    expect(text).toContain("Sennheiser HD 650");
    expect(text).toContain("Headphone correction");
    expect(text).toContain("Harman Target");
    expect(text).toContain("Preset by oratory1990");
  });

  it("has a translated name when nobody named it", async () => {
    await setup({
      current: outputView({ preset: "own:1" }),
      presets: [ownPreset({ name: "", unnamed: "customCorrection" })],
    });
    expect(panel()!.textContent).toContain("Custom correction");
    expect(panel()!.textContent).toContain("Your own preset");
  });

  it("leads to the editor, called after what is there", async () => {
    await setup({ presets: [headphones()] });
    expect(button("Advanced editor")).toBeTruthy();
    expect(button("Edit correction")).toBeNull();
  });
});

describe("moved dots", () => {
  it("can be saved and reset, and only then", async () => {
    const { becomes } = await setup();
    expect(button("Save as preset")).toBeNull();
    expect(button("Reset my changes")).toBeNull();
    expect(panel()!.textContent).toContain("Drag the dots to shape the sound");
    await becomes({ current: moved() });
    expect(button("Save as preset")).toBeTruthy();
    expect(button("Reset my changes")).toBeTruthy();
  });

  it("are saved under a name asked for in place", async () => {
    await setup({ current: moved() });
    await click(button("Save as preset")!);
    const field = screen.getByRole<HTMLInputElement>("textbox", {
      name: "Preset name",
    });
    expect(field.value).toBe("My preset");
    expect(document.activeElement).toBe(field);
    fireEvent.change(field, { target: { value: "  Late nights " } });
    await act(async () => void fireEvent.submit(field));
    expect(changes()).toEqual([
      ["eq_save_own", { output: "usb:dac", preset: null, name: "Late nights" }],
    ]);
    expect(screen.queryByRole("textbox")).toBeNull();
  });

  it("are saved without a name if the suggested one stays", async () => {
    await setup({ current: moved() });
    await click(button("Save as preset")!);
    await click(button("Save")!);
    expect(changes()).toEqual([
      ["eq_save_own", { output: "usb:dac", preset: null, name: "" }],
    ]);
  });

  it("are saved under a name that is still free", async () => {
    const presets = [
      ownPreset({ name: "", unnamed: "myPreset" }),
      ownPreset({ id: "own:2", name: "my PRESET 2" }),
      headphones({ name: "My preset 3" }),
    ];
    await setup({ presets, current: moved() });
    await click(button("Save as preset")!);
    expect(screen.getByRole<HTMLInputElement>("textbox").value).toBe(
      "My preset 3",
    );
    await click(button("Save")!);
    expect(changes()).toEqual([
      ["eq_save_own", { output: "usb:dac", preset: null, name: "My preset 3" }],
    ]);
  });

  it("are saved with the preset that is shown", async () => {
    const own = ownPreset();
    await setup({ presets: [own], current: moved({ preset: own.id }) });
    await click(button("Save as new")!);
    vi.mocked(invoke).mockRejectedValueOnce({ kind: "presetSwitched" });
    const field = screen.getByRole<HTMLInputElement>("textbox");
    fireEvent.change(field, { target: { value: "Mine" } });
    await click(button("Save")!);
    expect(vi.mocked(invoke)).toHaveBeenLastCalledWith("eq_save_own", {
      output: "usb:dac",
      preset: own.id,
      name: "Mine",
    });
    expect(screen.getByText(/^The preset was switched/)).toBeTruthy();
    expect(field.value).toBe("Mine");
    expect(field.isConnected).toBe(true);
  });

  it("aren't saved with a preset that came while the name was typed", async () => {
    const [mine, other] = [ownPreset(), ownPreset({ id: "own:2" })];
    const presets = [mine, other];
    const { store } = await setup({
      presets,
      current: moved({ preset: mine.id }),
    });
    await click(button("Save as new")!);
    const current = moved({ preset: other.id });
    backend = eqState({ rev: 50, presets, current });
    act(() => store.set(receiveEqStateAtom, backend));
    await click(button("Save")!);
    expect(changes()).toEqual([
      ["eq_save_own", { output: "usb:dac", preset: mine.id, name: "" }],
    ]);
  });

  it("keep the name being typed if saving fails", async () => {
    await setup({ current: moved() });
    await click(button("Save as preset")!);
    vi.mocked(invoke).mockRejectedValueOnce({ kind: "write" });
    await click(button("Save")!);
    expect(screen.getByRole("textbox")).toBeTruthy();
  });

  it("aren't saved after Escape, which only closes the field", async () => {
    await setup({ current: moved() });
    await pressKeyOn(button("Save as preset")!);
    await key("Escape");
    expect(screen.queryByRole("textbox")).toBeNull();
    expect(panel()).toBeTruthy();
    expect(document.activeElement).toBe(button("Save as preset"));
    expect(changes()).toEqual([]);
  });

  it("update an own preset, or make a new one", async () => {
    await setup({
      current: moved({ preset: "own:1" }),
      presets: [ownPreset({ name: "<b>Late</b>" })],
    });
    expect(button("Save as preset")).toBeNull();
    await click(button("Update <b>Late</b>")!);
    expect(changes()).toEqual([["eq_update_own", { output: "usb:dac" }]]);
    await click(button("Save as new")!);
    expect(screen.getByRole("textbox")).toBeTruthy();
  });

  it("come back with Undo", async () => {
    await setup({ current: moved() });
    answers.eq_reset_taste = 7;
    answers.eq_undo = true;
    await click(button("Reset my changes")!);
    await click(screen.getByRole("button", { name: "Undo" }));
    expect(changes()).toEqual([
      ["eq_reset_taste", { output: "usb:dac" }],
      ["eq_undo", { token: 7 }],
    ]);
    expect(screen.queryByText("This can't be undone any more")).toBeNull();
  });

  it("say when Undo comes too late", async () => {
    await setup({ current: moved() });
    answers.eq_reset_taste = 7;
    answers.eq_undo = false;
    await click(button("Reset my changes")!);
    await click(screen.getByRole("button", { name: "Undo" }));
    expect(screen.getByText("This can't be undone any more")).toBeTruthy();
  });
});

describe("Hold for original", () => {
  it("needs something to compare", async () => {
    const { becomes, store } = await setup({ quieterDb: 3 });
    const isDisabled = () =>
      button("Hold for original")!.getAttribute("aria-disabled");
    expect(isDisabled()).toBe("true");
    store.set(isPlayingAtom, true);
    await becomes({ canHold: true, changing: true });
    expect(isDisabled()).toBe("false");
  });

  it("looks unavailable at once when switched off, not between songs", async () => {
    const { becomes } = await setup({ canHold: true, quieterDb: 3 });
    const isDisabled = () =>
      button("Hold for original")!.getAttribute("aria-disabled");
    await becomes({ canHold: false, changing: false });
    expect(isDisabled()).toBe("false");
    await becomes({ canHold: true, changing: true });
    await becomes({
      canHold: false,
      changing: false,
      quieterDb: 0,
      current: outputView({ on: false }),
    });
    expect(isDisabled()).toBe("true");
  });

  it("ends when the panel closes", async () => {
    await setup({ canHold: true });
    await act(async () => {
      fireEvent.pointerDown(button("Hold for original")!, {
        pointerId: 1,
        buttons: 1,
      });
    });
    await key("Escape");
    expect(changes()).toEqual([
      ["eq_hold", { output: "usb:dac", on: true }],
      ["eq_hold", { output: "usb:dac", on: false }],
    ]);
  });
});
