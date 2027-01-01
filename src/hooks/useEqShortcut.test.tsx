import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, renderHook, screen } from "@testing-library/react";
import { Provider, createStore } from "jotai";
import type { PropsWithChildren } from "react";
import { invoke } from "@tauri-apps/api/core";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

import type { EqState } from "../api/equalizer";
import type { TidalVideo } from "../types";
import { receiveEqStateAtom } from "../atoms/equalizer";
import { currentVideoAtom } from "../atoms/video";
import { eqState, outputView } from "../components/equalizer/testState";
import { useUndoToast } from "../components/equalizer/useUndoToast";
import { ToastProvider } from "../contexts/ToastContext";
import { useEqShortcut } from "./useEqShortcut";

const NO_OUTPUT = { kind: "noOutput" };
const unknown = outputView({ key: "", name: "" });

/** What `eq_toggle` answers, in turn. */
let answers: unknown[];
const toggles = () => vi.mocked(invoke).mock.calls.length;

beforeEach(() => {
  vi.useFakeTimers();
  answers = [];
  vi.mocked(invoke).mockReset();
  vi.mocked(invoke).mockImplementation(async (cmd) => {
    expect(cmd).toBe("eq_toggle");
    const answer = answers.shift();
    if (typeof answer === "string") return answer;
    throw answer;
  });
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

function setup(state: Partial<EqState> = {}) {
  const store = createStore();
  let watching = 0;
  const sub = store.sub;
  store.sub = (...args) => {
    const end = sub(...args);
    watching++;
    return () => {
      watching--;
      end();
    };
  };
  let rev = 0;
  const receive = (over: Partial<EqState>) =>
    store.set(receiveEqStateAtom, eqState({ rev: ++rev, ...over }));
  receive(state);
  const wrapper = ({ children }: PropsWithChildren) => (
    <Provider store={store}>
      <ToastProvider>{children}</ToastProvider>
    </Provider>
  );
  const { result } = renderHook(
    () => ({ press: useEqShortcut(), offerUndo: useUndoToast() }),
    { wrapper },
  );
  return {
    receives: (over: Partial<EqState>) => act(async () => receive(over)),
    showsVideo: () => act(() => store.set(currentVideoAtom, {} as TidalVideo)),
    watching: () => watching,
    toggle: () => result.current.press(),
    offerUndo: (message: string) =>
      act(() => result.current.offerUndo(message, 1)),
    press: (isWanted?: () => boolean) =>
      act(async () => void result.current.press(isWanted)),
  };
}
const later = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));
const says = (text: string) => screen.queryAllByText(text).length;

describe("the equalizer's shortcut", () => {
  it("says what it did", async () => {
    const { press } = setup();
    answers = ["on", "off", "bitPerfect"];
    await press();
    expect(says("Equalizer on")).toBe(1);
    await press();
    expect(says("Equalizer off")).toBe(1);
    expect(says("Equalizer on")).toBe(0);
    await press();
    expect(says("The equalizer isn't available in bit-perfect mode")).toBe(1);
  });

  // That it still works is tested in `eq/hub.rs`.
  it("leaves a message with Undo", async () => {
    const { press, offerUndo, receives } = setup();
    offerUndo("Changes reset");
    answers = ["on"];
    await press();
    await receives({ undo: { newest: 1, works: [1] } });
    expect(says("Equalizer on")).toBe(1);
    expect(says("Changes reset")).toBe(1);
  });

  it("says when it starts with the next track", async () => {
    const { press } = setup({ status: "afterTrack" });
    answers = ["on", "off"];
    await press();
    expect(says("Equalizer on — starts with the next track")).toBe(1);
    await press();
    expect(says("Equalizer off")).toBe(1);
  });

  it("says during a video that its sound stays as it is", async () => {
    const { press, showsVideo } = setup({ status: "afterTrack" });
    showsVideo();
    answers = ["on", "off", "bitPerfect"];
    await press();
    expect(says("Equalizer on — it doesn't change video sound")).toBe(1);
    await press();
    expect(says("Equalizer off — it doesn't change video sound")).toBe(1);
    await press();
    expect(says("The equalizer isn't available in bit-perfect mode")).toBe(1);
  });

  it("is about the output playing now, also with another one waiting", async () => {
    const { press } = setup({ next: outputView({ key: "pci", name: "K7" }) });
    answers = ["off"];
    await press();
    expect(says("Equalizer off")).toBe(1);
  });

  it("waits for the output on the first press, and switches once", async () => {
    const { press, receives } = setup({ current: unknown });
    answers = [NO_OUTPUT, "off", "on"];
    await press();
    await receives({ current: unknown });
    await press();
    expect(toggles()).toBe(1);
    await receives({ current: outputView() });
    await receives({ current: outputView() });
    expect(toggles()).toBe(2);
    expect(says("Equalizer off")).toBe(1);
    await later(3000);
    expect(toggles()).toBe(2);
    await press();
    expect(says("Equalizer on")).toBe(1);
  });

  it("ignores a second press before the first answer", async () => {
    const { toggle } = setup({ current: unknown });
    answers = ["off", "on"];
    await act(async () => {
      void toggle();
      void toggle();
    });
    expect(toggles()).toBe(1);
  });

  it("gives up after a moment and says why", async () => {
    const { press, receives } = setup({ current: unknown });
    answers = [NO_OUTPUT, "on"];
    await press();
    await later(1900);
    expect(says("SONE can't tell which output is in use")).toBe(0);
    await later(200);
    expect(says("SONE can't tell which output is in use")).toBe(1);
    await receives({ current: outputView() });
    expect(toggles()).toBe(1);
    await press();
    expect(says("Equalizer on")).toBe(1);
  });

  it("says it once however often it was pressed", async () => {
    const { press } = setup({ current: unknown });
    answers = [NO_OUTPUT];
    await press();
    await press();
    await later(2100);
    expect(says("SONE can't tell which output is in use")).toBe(1);
  });

  it("says it if only the later press still wants to know", async () => {
    const { press } = setup({ current: unknown });
    answers = [NO_OUTPUT, NO_OUTPUT];
    await press(() => false);
    await press();
    await later(2100);
    expect(says("SONE can't tell which output is in use")).toBe(1);
    await later(3000);
    await press(() => false);
    await later(2100);
    expect(says("SONE can't tell which output is in use")).toBe(0);
  });

  it("doesn't try again after another error", async () => {
    const { press, receives } = setup({ current: unknown });
    answers = [{ kind: "unknownOutput" }, "on"];
    await press();
    await receives({ current: outputView() });
    expect(toggles()).toBe(1);
  });

  it("waits for nothing any more once it has the answer", async () => {
    const { press, receives, watching } = setup({ current: unknown });
    const before = watching();
    answers = [NO_OUTPUT, "on"];
    await press();
    expect(watching()).toBe(before + 1);
    expect(vi.getTimerCount()).toBe(1);
    await receives({ current: outputView() });
    expect(watching()).toBe(before);
    // The message's own.
    expect(vi.getTimerCount()).toBe(1);
    await later(3000);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("asks only once more", async () => {
    const { press, receives } = setup({ current: unknown });
    answers = [NO_OUTPUT, NO_OUTPUT, "on"];
    await press();
    await receives({ current: outputView() });
    expect(toggles()).toBe(2);
    expect(says("SONE can't tell which output is in use")).toBe(1);
  });
});
