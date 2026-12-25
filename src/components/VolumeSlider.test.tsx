import { afterEach, describe, it, expect, vi } from "vitest";
import {
  act,
  cleanup,
  render,
  fireEvent,
  screen,
} from "@testing-library/react";
import { Provider, createStore } from "jotai";
import type { PropsWithChildren } from "react";

// VolumeSlider -> usePlaybackActions -> invoke("set_volume"). Mock the Tauri
// bridge so setVolume's store.set still runs but the IPC call is a no-op.
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn().mockResolvedValue(undefined),
}));

import VolumeSlider from "./VolumeSlider";
import {
  volumeAtom,
  bitPerfectAtom,
  preMuteVolumeAtom,
} from "../atoms/playback";
import { currentVideoAtom } from "../atoms/video";
import { castTargetAtom, castVolumeControlAtom } from "../atoms/cast";
import type { TidalVideo } from "../types";
// usePlaybackActions (used by VolumeSlider) calls useToast(), which throws
// outside a ToastProvider — so the rendered tree must be wrapped in it.
import { ToastProvider } from "../contexts/ToastContext";

afterEach(cleanup);

function setup(
  initial: {
    volume?: number;
    bitPerfect?: boolean;
    currentVideo?: boolean;
  } = {},
) {
  const store = createStore();
  store.set(volumeAtom, initial.volume ?? 0.5);
  store.set(bitPerfectAtom, initial.bitPerfect ?? false);
  if (initial.currentVideo)
    store.set(currentVideoAtom, {
      id: 9,
      title: "V",
      duration: 100,
    } as TidalVideo);
  const wrapper = ({ children }: PropsWithChildren) => (
    <Provider store={store}>
      <ToastProvider>{children}</ToastProvider>
    </Provider>
  );
  const { container } = render(<VolumeSlider />, { wrapper });
  // Outer container div is where the wheel listener lives.
  const el = container.firstChild as Element;
  return { store, el };
}

describe("VolumeSlider scroll-to-adjust", () => {
  it("raises volume by 0.05 on scroll up", () => {
    const { store, el } = setup({ volume: 0.5 });
    fireEvent.wheel(el, { deltaY: -100 });
    expect(store.get(volumeAtom)).toBeCloseTo(0.55, 5);
  });

  it("lowers volume by 0.05 on scroll down", () => {
    const { store, el } = setup({ volume: 0.5 });
    fireEvent.wheel(el, { deltaY: 100 });
    expect(store.get(volumeAtom)).toBeCloseTo(0.45, 5);
  });

  it("clamps at 1 when scrolling up near the top", () => {
    const { store, el } = setup({ volume: 0.98 });
    fireEvent.wheel(el, { deltaY: -100 });
    expect(store.get(volumeAtom)).toBe(1);
  });

  it("clamps at 0 when scrolling down near the bottom", () => {
    const { store, el } = setup({ volume: 0.02 });
    fireEvent.wheel(el, { deltaY: 100 });
    expect(store.get(volumeAtom)).toBe(0);
  });

  it("ignores scroll while bit-perfect is active", () => {
    const { store, el } = setup({ volume: 0.5, bitPerfect: true });
    fireEvent.wheel(el, { deltaY: -100 });
    expect(store.get(volumeAtom)).toBe(0.5);
  });

  it("scrolling adjusts video volume while bit-perfect is on", () => {
    const { store, el } = setup({
      volume: 0.5,
      bitPerfect: true,
      currentVideo: true,
    });
    fireEvent.wheel(el, { deltaY: -100 });
    expect(store.get(volumeAtom)).toBeCloseTo(0.55, 5);
  });

  it("reads the latest volume across successive scrolls (no stale closure)", () => {
    const { store, el } = setup({ volume: 0.5 });
    fireEvent.wheel(el, { deltaY: -100 });
    fireEvent.wheel(el, { deltaY: -100 });
    expect(store.get(volumeAtom)).toBeCloseTo(0.6, 5);
  });

  it("prevents default page scroll when adjusting volume", () => {
    const { el } = setup({ volume: 0.5 });
    expect(fireEvent.wheel(el, { deltaY: -100 })).toBe(false);
  });

  it("does not prevent default while bit-perfect is active", () => {
    const { el } = setup({ volume: 0.5, bitPerfect: true });
    expect(fireEvent.wheel(el, { deltaY: -100 })).toBe(true);
  });
});

it("names its slider", () => {
  setup();
  expect(screen.getByRole("slider", { name: "Volume" })).toBeTruthy();
});

describe("VolumeSlider mute button", () => {
  it("unmutes to the level from before mute", () => {
    const { store } = setup({ volume: 0.6 });
    fireEvent.click(screen.getByRole("button", { name: "Mute" }));
    expect(store.get(volumeAtom)).toBe(0);
    expect(store.get(preMuteVolumeAtom)).toBe(0.6);
    fireEvent.click(screen.getByRole("button", { name: "Unmute" }));
    expect(store.get(volumeAtom)).toBe(0.6);
  });

  it("unmutes to half volume when no level was saved", () => {
    const { store } = setup({ volume: 0 });
    fireEvent.click(screen.getByRole("button", { name: "Unmute" }));
    expect(store.get(volumeAtom)).toBe(0.5);
  });

  it("does nothing while bit-perfect locks the volume", () => {
    const { store } = setup({ volume: 0.6, bitPerfect: true });
    const button = screen.getByRole("button", { name: "Mute" });
    expect((button as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(button);
    expect(store.get(volumeAtom)).toBe(0.6);
    expect(store.get(preMuteVolumeAtom)).toBe(0);
  });

  it("mutes a video while bit-perfect is on", () => {
    const { store } = setup({
      volume: 0.6,
      bitPerfect: true,
      currentVideo: true,
    });
    fireEvent.click(screen.getByRole("button", { name: "Mute" }));
    expect(store.get(volumeAtom)).toBe(0);
    expect(store.get(preMuteVolumeAtom)).toBe(0.6);
  });
});

describe("VolumeSlider while casting", () => {
  const DEVICE = {
    id: "d1",
    name: "Living Room",
    model: null,
    host: "192.168.1.20",
    port: 8009,
  };

  it("scrolls in the device's own step", () => {
    const { store, el } = setup({ volume: 0.5 });
    store.set(castTargetAtom, DEVICE);
    store.set(castVolumeControlAtom, { step: 0.04, fixed: false });
    fireEvent.wheel(el, { deltaY: -100 });
    expect(store.get(volumeAtom)).toBe(0.54);
  });

  it("scrolls 2 % when the device names no step", () => {
    const { store, el } = setup({ volume: 0.5 });
    store.set(castTargetAtom, DEVICE);
    fireEvent.wheel(el, { deltaY: 100 });
    expect(store.get(volumeAtom)).toBe(0.48);
  });

  it("is disabled for a device with a fixed volume", () => {
    const { store, el } = setup({ volume: 0.5 });
    act(() => {
      store.set(castTargetAtom, DEVICE);
      store.set(castVolumeControlAtom, { step: null, fixed: true });
    });
    fireEvent.wheel(el, { deltaY: -100 });
    expect(store.get(volumeAtom)).toBe(0.5);
    expect((screen.getByLabelText("Volume") as HTMLInputElement).disabled).toBe(
      true,
    );
  });
});
