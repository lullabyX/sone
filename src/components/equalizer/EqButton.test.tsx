import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { Provider, createStore } from "jotai";
import type { EqState } from "../../api/equalizer";
import { castTargetAtom } from "../../atoms/cast";
import {
  eqStateAtom,
  eqWindowAtom,
  type EqWindow,
} from "../../atoms/equalizer";
import { isPlayingAtom } from "../../atoms/playback";
import { loadLanguage } from "../../i18n";
import { markPlaybackLoading } from "../../lib/playbackPosition";
import EqButton from "./EqButton";

beforeEach(() => vi.useFakeTimers());
afterEach(async () => {
  cleanup();
  markPlaybackLoading(false);
  vi.useRealTimers();
  await loadLanguage("en");
});

const DEVICE = {
  id: "d1",
  name: "Living Room",
  model: null,
  host: "192.168.1.20",
  port: 8009,
};

const ON = { changing: true, quieterDb: 5 };
/** Between two songs, and when nothing plays. */
const SILENT = { changing: false, quieterDb: 5 };
const OFF = { changing: false, quieterDb: 0 };

function setup(state: Partial<EqState> | null = null, isPlaying = false) {
  const store = createStore();
  store.set(eqStateAtom, state as EqState | null);
  store.set(isPlayingAtom, isPlaying);
  render(
    <Provider store={store}>
      <EqButton />
    </Provider>,
  );
  return {
    store,
    becomes: (next: Partial<EqState>) =>
      act(() => store.set(eqStateAtom, next as EqState)),
  };
}

const button = () => screen.getByRole("button", { name: "Equalizer" });
const isLit = () => button().classList.contains("text-th-accent");

it("is named and has a tooltip", async () => {
  setup();
  expect(button().title).toBe("Equalizer");
  await act(() => loadLanguage("fr"));
  expect(screen.getByRole("button", { name: "Égaliseur" })).toBeTruthy();
});

it("opens the panel", () => {
  const { store } = setup();
  expect(button().getAttribute("aria-expanded")).toBe("false");
  fireEvent.click(button());
  expect(store.get(eqWindowAtom)).toBe("panel");
});

it.each<EqWindow>(["panel", "editor"])("closes everything from the %s", (w) => {
  const { store } = setup();
  act(() => store.set(eqWindowAtom, w));
  expect(button().getAttribute("aria-expanded")).toBe("true");
  fireEvent.click(button());
  expect(store.get(eqWindowAtom)).toBe("closed");
});

describe("while casting", () => {
  it("is unlit, says why and still opens the panel", () => {
    const { store } = setup(ON, true);
    expect(isLit()).toBe(true);
    act(() => store.set(castTargetAtom, DEVICE));
    expect(isLit()).toBe(false);
    expect(button().title).toBe("Equalizer · Not used while casting");
    fireEvent.click(button());
    expect(store.get(eqWindowAtom)).toBe("panel");
    act(() => store.set(castTargetAtom, null));
    expect(isLit()).toBe(true);
    expect(button().title).toBe("Equalizer");
  });

  it("doesn't take a playing cast for a gap between songs", () => {
    const { store } = setup(SILENT, false);
    act(() => {
      store.set(castTargetAtom, DEVICE);
      store.set(isPlayingAtom, true);
    });
    expect(isLit()).toBe(false);
  });
});

describe("accent", () => {
  it("shows only while the sound is changed", () => {
    const { becomes, store } = setup();
    expect(isLit()).toBe(false);
    becomes(SILENT);
    expect(isLit()).toBe(false);
    act(() => store.set(eqWindowAtom, "panel"));
    expect(isLit()).toBe(false);
    becomes(ON);
    expect(isLit()).toBe(true);
  });

  it("goes at once when the equalizer is switched off", () => {
    const { becomes } = setup(ON, true);
    becomes(OFF);
    expect(isLit()).toBe(false);
  });

  it("stays while the next song loads, however long that takes", () => {
    const { becomes } = setup(ON, true);
    becomes(SILENT);
    act(() => vi.advanceTimersByTime(20_000));
    expect(isLit()).toBe(true);
    becomes(ON);
    expect(isLit()).toBe(true);
  });

  it("stays when a paused song is skipped", () => {
    const { becomes } = setup(ON, false);
    becomes(SILENT);
    act(() => vi.advanceTimersByTime(500));
    expect(isLit()).toBe(true);
    becomes(ON);
    act(() => vi.advanceTimersByTime(5000));
    expect(isLit()).toBe(true);
  });

  it("stays when a paused song is skipped to one that loads slowly", () => {
    const { becomes, store } = setup(ON, false);
    act(() => markPlaybackLoading(true));
    becomes(SILENT);
    act(() => vi.advanceTimersByTime(20_000));
    expect(isLit()).toBe(true);
    act(() => {
      store.set(isPlayingAtom, true);
      markPlaybackLoading(false);
    });
    act(() => vi.advanceTimersByTime(5000));
    expect(isLit()).toBe(true);
  });

  it("stays while a busy device is tried again", () => {
    const { becomes, store } = setup(ON, true);
    act(() => markPlaybackLoading(true));
    becomes(SILENT);
    act(() => store.set(isPlayingAtom, false));
    act(() => vi.advanceTimersByTime(20_000));
    expect(isLit()).toBe(true);
  });

  it("goes soon after a song failed to load", () => {
    const { becomes } = setup(ON, false);
    act(() => markPlaybackLoading(true));
    becomes(SILENT);
    act(() => vi.advanceTimersByTime(5000));
    act(() => markPlaybackLoading(false));
    act(() => vi.advanceTimersByTime(1000));
    expect(isLit()).toBe(false);
  });

  it("goes at once when the equalizer is switched off while a song loads", () => {
    const { becomes } = setup(ON, false);
    act(() => markPlaybackLoading(true));
    becomes(OFF);
    expect(isLit()).toBe(false);
  });

  it("doesn't come on before the first song is heard", () => {
    const { store } = setup(SILENT, false);
    act(() => markPlaybackLoading(true));
    expect(isLit()).toBe(false);
    act(() => store.set(eqStateAtom, ON as EqState));
    expect(isLit()).toBe(true);
  });

  it("goes soon after the music has stopped", () => {
    const { becomes, store } = setup(ON, true);
    act(() => store.set(isPlayingAtom, false));
    becomes(SILENT);
    act(() => vi.advanceTimersByTime(1000));
    expect(isLit()).toBe(false);
  });
});
