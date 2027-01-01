import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, renderHook, screen } from "@testing-library/react";
import { Provider, createStore } from "jotai";
import type { PropsWithChildren } from "react";
import { invoke } from "@tauri-apps/api/core";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

import type { EqState, Taste } from "../api/equalizer";
import { eqStateAtom, receiveEqStateAtom } from "../atoms/equalizer";
import { ToastProvider } from "../contexts/ToastContext";
import { useEqualizer } from "./useEqualizer";

const DAC = "usb:1234:0001:DAC/0";
const SPEAKER = "pci:0000:00:1f.3/0";
const dots = (bass: number): Taste => [0, bass, 0, 0, 0];

function state(rev: number, taste: Taste, key = DAC): EqState {
  const output = {
    name: "",
    on: true,
    tasteMoved: false,
    preset: null,
    alsoUsedOn: [],
  };
  return {
    rev,
    status: "ready",
    current: { ...output, key, taste },
    next: null,
    presets: [],
    changing: true,
    quieterDb: 1,
    canHold: true,
    delayMs: 200,
    canTellOutputs: true,
    sharedPorts: false,
    saveFailed: false,
    fileProblem: null,
    changedDespiteProblem: false,
    undo: { newest: 0, works: [] },
  };
}

interface Sent {
  cmd: string;
  args: Record<string, unknown>;
  answer: (value?: unknown) => Promise<void>;
  fail: (err: unknown) => Promise<void>;
}

/** Changes that reached the backend, each waiting for its answer. */
let sent: Sent[];
/** What `eq_get_state` says. */
let truth: EqState;
let frames: Map<number, FrameRequestCallback>;

beforeEach(() => {
  sent = [];
  truth = state(1, dots(0));
  frames = new Map();
  let id = 0;
  vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
    frames.set(++id, cb);
    return id;
  });
  vi.stubGlobal("cancelAnimationFrame", (n: number) => frames.delete(n));
  vi.mocked(invoke).mockImplementation((cmd, args) =>
    cmd === "eq_get_state"
      ? Promise.resolve(truth)
      : new Promise((resolve, reject) => {
          sent.push({
            cmd,
            args: args as Record<string, unknown>,
            answer: (value = null) => act(async () => resolve(value)),
            fail: (err) => act(async () => reject(err as Error)),
          });
        }),
  );
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

const nextFrame = () =>
  act(async () => {
    const due = [...frames.values()];
    frames.clear();
    due.forEach((cb) => cb(0));
  });

function setup() {
  const store = createStore();
  store.set(eqStateAtom, truth);
  const wrapper = ({ children }: PropsWithChildren) => (
    <Provider store={store}>
      <ToastProvider>{children}</ToastProvider>
    </Provider>
  );
  const { result, unmount } = renderHook(() => useEqualizer(), { wrapper });
  return {
    store,
    unmount,
    eq: () => result.current,
    set: (output: string, taste: Taste) =>
      act(() => result.current.setTaste(output, taste)),
    flush: () => act(() => result.current.flushTaste()),
    shown: () => result.current.state!.current.taste,
    receives: (s: EqState) => act(() => store.set(receiveEqStateAtom, s)),
  };
}
const commands = () => sent.map((s) => s.cmd);
const tastes = () => sent.map((s) => s.args.taste);

describe("dots", () => {
  it("sends the last value once per frame", async () => {
    const { set } = setup();
    set(DAC, dots(1));
    set(DAC, dots(2));
    set(DAC, dots(3));
    expect(sent).toEqual([]);
    await nextFrame();
    expect(tastes()).toEqual([dots(3)]);
    expect(sent[0].args.output).toBe(DAC);
    await sent[0].answer();
    set(DAC, dots(4));
    expect(sent).toHaveLength(1);
    await nextFrame();
    expect(tastes()).toEqual([dots(3), dots(4)]);
  });

  it("waits for the answer, then sends only the newest", async () => {
    const { set } = setup();
    set(DAC, dots(1));
    await nextFrame();
    for (const bass of [2, 3, 4]) {
      set(DAC, dots(bass));
      await nextFrame();
    }
    expect(tastes()).toEqual([dots(1)]);
    await sent[0].answer();
    expect(tastes()).toEqual([dots(1), dots(4)]);
    await sent[1].answer();
    await nextFrame();
    expect(sent).toHaveLength(2);
  });

  it("an answer within the same frame doesn't bring a second one", async () => {
    const { set } = setup();
    set(DAC, dots(1));
    await nextFrame();
    set(DAC, dots(2));
    await sent[0].answer();
    expect(sent).toHaveLength(1);
    await nextFrame();
    expect(tastes()).toEqual([dots(1), dots(2)]);
  });

  it("flush sends at once, and only once", async () => {
    const { set, flush } = setup();
    set(DAC, dots(1));
    set(DAC, dots(2));
    flush();
    expect(tastes()).toEqual([dots(2)]);
    flush();
    await nextFrame();
    await sent[0].answer();
    await nextFrame();
    expect(sent).toHaveLength(1);
  });

  it("flush during a call sends right after its answer", async () => {
    const { set, flush } = setup();
    set(DAC, dots(1));
    flush();
    set(DAC, dots(2));
    flush();
    expect(sent).toHaveLength(1);
    await sent[0].answer();
    expect(tastes()).toEqual([dots(1), dots(2)]);
  });

  it("stay with the output they were made for", async () => {
    const { set, receives } = setup();
    set(DAC, dots(1));
    receives(state(2, dots(0), SPEAKER));
    set(SPEAKER, dots(5));
    await nextFrame();
    await sent[0].answer();
    await nextFrame();
    expect(sent.map((s) => [s.args.output, s.args.taste])).toEqual([
      [DAC, dots(1)],
      [SPEAKER, dots(5)],
    ]);
  });

  it("are sent even if the panel closes meanwhile", async () => {
    const { set, unmount } = setup();
    set(DAC, dots(1));
    unmount();
    await nextFrame();
    expect(tastes()).toEqual([dots(1)]);
  });
});

describe("the shown dots", () => {
  it("follow the pointer at once, whatever older states say", async () => {
    const { set, shown, receives } = setup();
    set(DAC, dots(1));
    expect(shown()).toEqual(dots(1));
    await nextFrame();
    set(DAC, dots(2));
    receives(state(2, dots(1)));
    expect(shown()).toEqual(dots(2));
    truth = state(2, dots(1));
    await sent[0].answer();
    expect(shown()).toEqual(dots(2));
  });

  it("are the backend's once the last change is answered", async () => {
    const { set, flush, shown, store } = setup();
    set(DAC, dots(12));
    flush();
    truth = state(2, dots(10));
    await sent[0].answer();
    expect(shown()).toEqual(dots(10));
    expect(store.get(eqStateAtom)?.rev).toBe(2);
  });

  it("don't jump back when the answer comes before the event", async () => {
    const { set, flush, eq } = setup();
    const seen: Taste[] = [];
    set(DAC, dots(3));
    flush();
    truth = state(2, dots(3));
    seen.push(eq().state!.current.taste);
    await sent[0].answer();
    seen.push(eq().state!.current.taste);
    expect(seen).toEqual([dots(3), dots(3)]);
  });

  it("stay when they move again while the state is asked for", async () => {
    const { set, flush, shown } = setup();
    let tell = (_: EqState) => {};
    const usual = vi.mocked(invoke).getMockImplementation()!;
    vi.mocked(invoke).mockImplementation((cmd, args) =>
      cmd === "eq_get_state"
        ? new Promise((resolve) => (tell = resolve))
        : usual(cmd, args),
    );
    set(DAC, dots(3));
    flush();
    await sent[0].answer();
    set(DAC, dots(4));
    await act(async () => tell(state(2, dots(3))));
    expect(shown()).toEqual(dots(4));
  });

  it("go back when the change failed", async () => {
    const { set, flush, shown } = setup();
    set(DAC, dots(3));
    flush();
    await sent[0].fail({ kind: "noOutput" });
    expect(shown()).toEqual(dots(0));
  });

  it("of another output are left alone", () => {
    const { set, shown } = setup();
    set(SPEAKER, dots(3));
    expect(shown()).toEqual(dots(0));
  });

  it("of an output waiting for the next track are shown there", () => {
    const { set, receives, eq } = setup();
    const both = state(2, dots(0));
    receives({ ...both, next: state(2, dots(0), SPEAKER).current });
    set(SPEAKER, dots(3));
    expect(eq().state!.next!.taste).toEqual(dots(3));
    expect(eq().state!.current.taste).toEqual(dots(0));
  });
});

describe("a drag", () => {
  it("sends its steps, but shows only the first and the last", async () => {
    const { eq, set, flush, shown, store } = setup();
    const seen = new Set<unknown>();
    const step = async (bass: number) => {
      act(() => eq().dragTaste(DAC, dots(bass)));
      seen.add(eq().state);
      await nextFrame();
      truth = { ...state(bass + 1, dots(bass)), quieterDb: bass };
      await sent[sent.length - 1].answer();
      act(() => store.set(receiveEqStateAtom, truth));
      seen.add(eq().state);
    };
    for (const bass of [1, 2, 3]) await step(bass);
    expect(tastes()).toEqual([dots(1), dots(2), dots(3)]);
    expect(seen.size).toBe(1);
    expect(shown()).toEqual(dots(0));
    expect(eq().state!.current.tasteMoved).toBe(true);
    set(DAC, dots(4));
    flush();
    expect(shown()).toEqual(dots(4));
    expect(tastes().slice(-1)).toEqual([dots(4)]);
  });

  it("doesn't hide what else changes", () => {
    const { eq, receives } = setup();
    act(() => eq().dragTaste(DAC, dots(1)));
    receives({ ...state(2, dots(1)), status: "afterTrack" });
    expect(eq().state!.status).toBe("afterTrack");
    receives(state(3, dots(5), SPEAKER));
    expect(eq().state!.current.taste).toEqual(dots(5));
  });

  it("comes back to the backend's dots when it fails", async () => {
    const { eq, set, flush, shown } = setup();
    act(() => eq().dragTaste(DAC, dots(1)));
    await nextFrame();
    await sent[0].fail({ kind: "noOutput" });
    set(DAC, dots(2));
    flush();
    await sent[1].fail({ kind: "noOutput" });
    expect(shown()).toEqual(dots(0));
  });
});

describe("other changes", () => {
  it("go one at a time, in order, none dropped", async () => {
    const { eq, set } = setup();
    set(DAC, dots(1));
    act(() => {
      void eq().setOn(DAC, false);
      void eq().setOn(DAC, true);
      void eq().usePreset(DAC, "own:1");
      eq().setTaste(DAC, dots(2));
      void eq().editBands(DAC, "own:1", []);
      void eq().editBands(DAC, "own:1", []);
      void eq().undo(7);
    });
    // The dots don't keep the switch waiting for a frame.
    for (let i = 0; i < 8; i++) {
      expect(sent).toHaveLength(i + 1);
      await sent[i].answer(true);
    }
    expect(commands()).toEqual([
      "eq_set_taste",
      "eq_set_on",
      "eq_set_on",
      "eq_use_preset",
      "eq_set_taste",
      "eq_edit_bands",
      "eq_edit_bands",
      "eq_undo",
    ]);
    expect([sent[1].args.on, sent[2].args.on]).toEqual([false, true]);
    expect([sent[0].args.taste, sent[4].args.taste]).toEqual([
      dots(1),
      dots(2),
    ]);
  });

  it("aren't overtaken by dots that were waiting before them", async () => {
    const { eq } = setup();
    act(() => {
      void eq().setOn(DAC, true);
      eq().setTaste(DAC, dots(1));
      void eq().usePreset(DAC, "own:1");
      eq().setTaste(DAC, dots(2));
      eq().flushTaste();
    });
    for (let i = 0; i < 4; i++) await sent[i].answer(1);
    expect(sent.map((s) => s.args.taste ?? s.cmd)).toEqual([
      "eq_set_on",
      dots(1),
      "eq_use_preset",
      dots(2),
    ]);
  });

  it("go on after one that failed", async () => {
    const { eq } = setup();
    let first: unknown;
    act(() => {
      void eq()
        .usePreset(DAC, "own:9")
        .then((r) => (first = r));
      void eq().setOn(DAC, false);
    });
    await sent[0].fail({ kind: "unknownPreset" });
    expect(first).toBeNull();
    expect(screen.getByText("This preset no longer exists")).toBeTruthy();
    expect(commands()).toEqual(["eq_use_preset", "eq_set_on"]);
  });

  it("from two places share one queue", async () => {
    const store = createStore();
    const wrapper = ({ children }: PropsWithChildren) => (
      <Provider store={store}>
        <ToastProvider>{children}</ToastProvider>
      </Provider>
    );
    const a = renderHook(() => useEqualizer(), { wrapper }).result;
    const b = renderHook(() => useEqualizer(), { wrapper }).result;
    act(() => {
      void a.current.setOn(DAC, false);
      void b.current.setOn(DAC, true);
    });
    expect(sent).toHaveLength(1);
    await sent[0].answer();
    expect(sent).toHaveLength(2);
  });

  it("answer with what the next step needs", async () => {
    const { eq } = setup();
    const results: unknown[] = [];
    const run = async (change: () => Promise<unknown>, answer: unknown) => {
      act(() => void change().then((r) => results.push(r)));
      await sent[sent.length - 1].answer(answer);
    };
    await run(() => eq().setOn(DAC, true), null);
    await run(() => eq().resetTaste(DAC), 0);
    await run(() => eq().undo(0), false);
    await run(() => eq().toggle(), "bitPerfect");
    await run(() => eq().paste(DAC, "", "x"), null);
    expect(results).toEqual([true, 0, false, "bitPerfect", null]);
  });

  it("paste gives its error to the view instead of a toast", async () => {
    const { eq } = setup();
    let error: string | null = null;
    act(() => {
      void eq()
        .paste(DAC, "", "Channel: L")
        .then((e) => (error = e));
    });
    await sent[0].fail({ kind: "unreadableLine", line: 1, text: "Channel: L" });
    expect(error).toBe("Line 1 can't be read: Channel: L");
    expect(screen.queryByText(/can't be read/)).toBeNull();
  });
});

describe("picking a version", () => {
  beforeEach(() => vi.useFakeTimers({ toFake: ["setTimeout"] }));
  const startsNext = () => act(() => vi.advanceTimersByTimeAsync(20));

  it("comes after the choices made before it", async () => {
    const { eq } = setup();
    act(() => {
      void eq().setOn(DAC, true);
      void eq().usePreset(DAC, "own:1");
      void eq().paste(DAC, "", "Filter 1: …");
      void eq().pick(DAC, "autoeq:x", true);
      void eq().endTrial();
    });
    expect(commands()).toEqual(["eq_set_on"]);
    for (let i = 0; i < 3; i++) await sent[i].answer(1);
    await startsNext();
    expect(commands()).toEqual([
      "eq_set_on",
      "eq_use_preset",
      "eq_paste",
      "eq_pick",
      "eq_end_trial",
    ]);
  });

  it("doesn't hold up later changes until it is answered", async () => {
    const { eq } = setup();
    act(() => {
      void eq().pick(DAC, "autoeq:x", false);
      void eq().setOn(DAC, true);
      void eq().pick(DAC, "autoeq:y", false);
    });
    // The backend takes a pick on another thread, so it gets a head start.
    expect(commands()).toEqual(["eq_pick"]);
    await startsNext();
    expect(commands()).toEqual(["eq_pick", "eq_set_on"]);
    await sent[1].answer();
    expect(commands()).toEqual(["eq_pick", "eq_set_on", "eq_pick"]);
  });

  it("lets later changes go on after it failed", async () => {
    const { eq } = setup();
    act(() => {
      void eq().pick(DAC, "autoeq:x", false);
      void eq().setOn(DAC, true);
    });
    await sent[0].fail({ kind: "presetUnavailable" });
    expect(commands()).toEqual(["eq_pick", "eq_set_on"]);
  });

  it("says nothing when something newer was chosen", async () => {
    const { eq } = setup();
    let picked: boolean | null | undefined;
    act(
      () =>
        void eq()
          .pick(DAC, "a", true)
          .then((r) => (picked = r)),
    );
    await sent[0].answer(false);
    expect(picked).toBe(false);
    expect(document.querySelector(".sone-toasts")).toBeNull();
  });

  it("says when the download failed", async () => {
    const { eq } = setup();
    let picked: boolean | null | undefined;
    act(
      () =>
        void eq()
          .pick(DAC, "a", false)
          .then((r) => (picked = r)),
    );
    await sent[0].fail({ kind: "presetUnavailable" });
    expect(picked).toBeNull();
    expect(screen.getByText(/Couldn't download this preset/)).toBeTruthy();
  });
});

it("counts what can end a waiting pick", async () => {
  // The rest would otherwise be sent during a later test.
  vi.useFakeTimers({ toFake: ["setTimeout"] });
  const { eq } = setup();
  const counted = (act: (actions: ReturnType<typeof eq>) => unknown) => {
    const before = eq().choices();
    act(eq());
    return eq().choices() - before;
  };
  const e = eq();
  for (const act of [
    () => e.pick(DAC, "a", true),
    () => e.usePreset(DAC, null),
    () => e.resumePreset(DAC, null),
    () => e.paste(DAC, "", "x"),
    () => e.saveOwn(DAC, null, ""),
    () => e.updateOwn(DAC),
    () => e.editBands(DAC, null, []),
    () => e.undoEdits("own:1"),
    () => e.remove("own:1"),
    () => e.undo(1),
  ])
    expect(counted(act)).toBe(1);
  for (const act of [
    () => e.setOn(DAC, true),
    () => e.hold(DAC, true),
    () => e.endTrial(),
    () => e.rename("own:1", "x"),
  ])
    expect(counted(act)).toBe(0);
});

it("sends nothing while the output isn't known", async () => {
  const { eq, set, flush, shown } = setup();
  set("", dots(3));
  flush();
  await act(async () => {
    expect(await eq().setOn("", true)).toBe(false);
    expect(await eq().usePreset("", "own:1")).toBeNull();
    expect(await eq().resumePreset("", "own:1")).toBe(false);
    expect(await eq().pick("", "a", false)).toBeNull();
    expect(await eq().paste("", "", "x")).not.toBeNull();
    await eq().hold("", true);
  });
  await nextFrame();
  expect(sent).toEqual([]);
  expect(shown()).toEqual(dots(0));
  expect(document.querySelector(".sone-toasts")).toBeNull();
});

it("says once that holding failed, whatever the release says", async () => {
  const { eq } = setup();
  const failed = () => screen.queryAllByText("An unexpected error occurred");
  act(() => {
    void eq().hold(DAC, true);
    void eq().hold(DAC, false);
  });
  await sent[0].fail("x");
  expect(sent[1].args).toEqual({ output: DAC, on: false });
  await sent[1].fail("x");
  expect(failed()).toHaveLength(1);
  act(() => {
    void eq().hold(DAC, true);
    void eq().hold(DAC, false);
  });
  await sent[2].answer();
  await sent[3].fail("x");
  expect(failed()).toHaveLength(2);
});

it("complains once about a drag that keeps failing", async () => {
  const { set } = setup();
  for (let i = 0; i < 5; i++) {
    set(DAC, dots(i + 1));
    await nextFrame();
    await sent[i].fail("invalid args");
  }
  expect(sent).toHaveLength(5);
  expect(screen.getAllByText("An unexpected error occurred")).toHaveLength(1);
});
