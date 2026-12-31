import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { Provider, createStore } from "jotai";
import { invoke } from "@tauri-apps/api/core";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

import { isPlayingAtom } from "../../atoms/playback";
import { ToastProvider } from "../../contexts/ToastContext";
import { markPlaybackLoading } from "../../lib/playbackPosition";
import HoldButton from "./HoldButton";

let sent: unknown[];
beforeEach(() => {
  vi.useFakeTimers();
  sent = [];
  vi.mocked(invoke).mockImplementation((_, args) => {
    sent.push(Object.values(args as object));
    return Promise.resolve(null);
  });
});
afterEach(() => {
  cleanup();
  markPlaybackLoading(false);
  vi.useRealTimers();
});

function setup() {
  const onHeard = vi.fn<(dim: boolean) => void>();
  const store = createStore();
  const ui = (
    output: string,
    disabled: boolean,
    isShortGap = true,
    isOn = true,
  ) => (
    <Provider store={store}>
      <ToastProvider>
        <HoldButton
          output={output}
          delayMs={500}
          isOn={isOn}
          disabled={disabled}
          isShortGap={isShortGap}
          onHeard={onHeard}
        />
      </ToastProvider>
    </Provider>
  );
  const view = render(ui("dac", false));
  return {
    onHeard,
    store,
    unmount: view.unmount,
    becomes: ({
      output = "dac",
      disabled = false,
      isShortGap = true,
      isOn = true,
    }) =>
      act(async () => view.rerender(ui(output, disabled, isShortGap, isOn))),
  };
}
const button = () => screen.getByRole("button", { name: "Hold for original" });
const wait = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));
const press = () =>
  act(async () => {
    fireEvent.pointerDown(button(), { pointerId: 1, buttons: 1 });
  });

describe("holds while", () => {
  it("the mouse button is down", async () => {
    setup();
    await press();
    expect(sent).toEqual([["dac", true]]);
    fireEvent.pointerUp(window, { pointerId: 1 });
    await wait(0);
    expect(sent).toEqual([
      ["dac", true],
      ["dac", false],
    ]);
  });

  it.each([" ", "Enter"])("the key %j is down", async (key) => {
    setup();
    expect(fireEvent.keyDown(button(), { key })).toBe(false);
    // Repeated, it must not reach the play/pause shortcut either.
    expect(fireEvent.keyDown(button(), { key, repeat: true })).toBe(false);
    await wait(0);
    expect(sent).toEqual([["dac", true]]);
    fireEvent.keyUp(window, { key });
    await wait(0);
    expect(sent).toHaveLength(2);
  });
});

describe("goes on while", () => {
  it.each([" ", "Enter"])("%j is held and the mouse moves", async (key) => {
    setup();
    fireEvent.keyDown(button(), { key });
    fireEvent.pointerMove(window, { pointerId: 1, buttons: 0 });
    fireEvent.pointerUp(window, { pointerId: 1 });
    fireEvent.keyUp(window, { key: "a" });
    await wait(1000);
    expect(sent).toEqual([["dac", true]]);
    fireEvent.keyUp(window, { key });
    await wait(0);
    expect(sent).toHaveLength(2);
  });

  it("the mouse is held and a key is released", async () => {
    setup();
    await press();
    fireEvent.keyUp(window, { key: "Enter" });
    fireEvent.pointerMove(window, { pointerId: 1, buttons: 3 });
    await wait(0);
    expect(sent).toEqual([["dac", true]]);
  });
});

it.each(["window blur", "output", "disabled", "unmount"])(
  "a key hold also ends with: %s",
  async (what) => {
    const { becomes, unmount } = setup();
    fireEvent.keyDown(button(), { key: " " });
    await wait(0);
    if (what === "window blur") fireEvent.blur(window);
    if (what === "output") await becomes({ output: "speakers" });
    if (what === "disabled") await becomes({ disabled: true });
    if (what === "unmount") unmount();
    await wait(0);
    expect(sent).toEqual([
      ["dac", true],
      ["dac", false],
    ]);
  },
);

it("doesn't start with another button or key", async () => {
  setup();
  fireEvent.pointerDown(button(), { pointerId: 1, button: 2, buttons: 2 });
  fireEvent.keyDown(button(), { key: "a" });
  await wait(0);
  expect(sent).toEqual([]);
});

describe("ends when", () => {
  type Setup = ReturnType<typeof setup>;
  it.each<[string, (s: Setup) => unknown]>([
    [
      "the pointer is taken away",
      () => fireEvent.pointerCancel(window, { pointerId: 1 }),
    ],
    ["the window loses the focus", () => fireEvent.blur(window)],
    [
      "the release was missed",
      () => fireEvent.pointerMove(window, { pointerId: 1, buttons: 0 }),
    ],
    [
      "only the right button is still down",
      () => fireEvent.pointerMove(window, { pointerId: 1, buttons: 2 }),
    ],
    ["the output changes", (s) => s.becomes({ output: "speakers" })],
    [
      "there is nothing to compare any more",
      (s) => s.becomes({ disabled: true }),
    ],
    ["the panel closes", (s) => s.unmount()],
  ])("%s", async (_, end) => {
    const s = setup();
    await press();
    await wait(600);
    await end(s);
    await wait(0);
    expect(sent).toEqual([
      ["dac", true],
      ["dac", false],
    ]);
    fireEvent.pointerUp(window, { pointerId: 1 });
    await wait(1000);
    expect(sent).toHaveLength(2);
  });

  it("the backend refuses", async () => {
    const { onHeard } = setup();
    vi.mocked(invoke).mockRejectedValueOnce({ kind: "noOutput" });
    await press();
    await wait(1000);
    expect(onHeard).not.toHaveBeenCalledWith(true);
    expect(button().getAttribute("aria-pressed")).toBe("false");
  });
});

describe("says once", () => {
  const toasts = () => screen.queryAllByText(/^SONE can't tell/).length;
  const refuse = { kind: "noOutput" };

  it("that holding failed, and still lets go", async () => {
    setup();
    vi.mocked(invoke).mockImplementation((_, args) => {
      sent.push(Object.values(args as object));
      return Promise.reject(refuse);
    });
    await press();
    await wait(50);
    expect(sent).toEqual([
      ["dac", true],
      ["dac", false],
    ]);
    expect(toasts()).toBe(1);
  });

  it("also when let go before the refusal", async () => {
    setup();
    let answer = () => {};
    vi.mocked(invoke).mockImplementation((_, args) => {
      sent.push(Object.values(args as object));
      return new Promise((_, reject) => (answer = () => reject(refuse)));
    });
    await press();
    fireEvent.pointerUp(window, { pointerId: 1 });
    await wait(10);
    await act(async () => answer());
    await wait(10);
    expect(sent).toHaveLength(2);
    await act(async () => answer());
    await wait(10);
    expect(toasts()).toBe(1);
  });

  it("that letting go failed", async () => {
    setup();
    await press();
    vi.mocked(invoke).mockRejectedValueOnce(refuse);
    fireEvent.pointerUp(window, { pointerId: 1 });
    await wait(50);
    expect(toasts()).toBe(1);
  });
});

describe("dims the curve", () => {
  it("when the change is due to be heard, both ways", async () => {
    const { onHeard } = setup();
    await press();
    await wait(499);
    expect(onHeard).not.toHaveBeenCalled();
    await wait(1);
    expect(onHeard.mock.calls).toEqual([[true]]);
    fireEvent.pointerUp(window, { pointerId: 1 });
    await wait(499);
    expect(onHeard).toHaveBeenCalledTimes(1);
    await wait(1);
    expect(onHeard.mock.calls).toEqual([[true], [false]]);
  });

  it("also after a short press", async () => {
    const { onHeard } = setup();
    await press();
    await wait(100);
    fireEvent.pointerUp(window, { pointerId: 1 });
    await wait(400);
    expect(onHeard.mock.calls).toEqual([[true]]);
    await wait(100);
    expect(onHeard.mock.calls).toEqual([[true], [false]]);
  });

  it("no longer once the original can't be playing", async () => {
    const { onHeard, becomes } = setup();
    await press();
    await wait(600);
    await becomes({ disabled: true });
    expect(onHeard.mock.calls).toEqual([[true], [false]]);
  });
});

describe("looks available", () => {
  const isDisabled = () => button().getAttribute("aria-disabled") === "true";

  it("between two songs, but starts nothing", async () => {
    const { becomes } = setup();
    await becomes({ disabled: true });
    await wait(500);
    expect(isDisabled()).toBe(false);
    await press();
    expect(sent).toEqual([]);
    await becomes({ disabled: false });
    await wait(5000);
    expect(isDisabled()).toBe(false);
  });

  it("not when switched off or flat", async () => {
    const { becomes } = setup();
    await becomes({ disabled: true, isShortGap: false });
    expect(isDisabled()).toBe(true);
  });

  it("while the next song loads", async () => {
    const { becomes } = setup();
    act(() => markPlaybackLoading(true));
    await becomes({ disabled: true });
    await wait(5000);
    expect(isDisabled()).toBe(false);
    act(() => markPlaybackLoading(false));
    await wait(1000);
    expect(isDisabled()).toBe(true);
  });
});

describe("says why there is nothing to compare", () => {
  const off = { disabled: true, isShortGap: false };

  it("while nothing plays", async () => {
    const { becomes } = setup();
    expect(button().title).toBe("");
    await becomes(off);
    expect(button().title).toBe("Play a song to compare");
  });

  it("while the equalizer is off", async () => {
    const { becomes } = setup();
    await becomes({ ...off, isOn: false });
    expect(button().title).toBe("Turn the equalizer on to compare");
  });

  it("while a song plays that it doesn't change", async () => {
    const { becomes, store } = setup();
    act(() => store.set(isPlayingAtom, true));
    await becomes(off);
    expect(button().title).toBe(
      "Nothing to compare: the sound isn't changed right now",
    );
  });
});
