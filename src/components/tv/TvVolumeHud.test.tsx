import { act, screen } from "@testing-library/react";
import { createStore } from "jotai";
import { expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

import { currentTrackAtom, volumeAtom } from "../../atoms/playback";
import type { Track } from "../../types";
import { castTargetAtom, castVolumeControlAtom } from "../../atoms/cast";
import { tvVolumeLockedPingAtom, tvVolumeOnTvAtom } from "../../atoms/tv";
import TvVolumeHud from "./TvVolumeHud";
import { mockInvoke, renderTv, renderTvHook, setupTvTest } from "./tvTestUtils";
import { useTvMediaCommands } from "./useTvMediaCommands";

setupTvTest();

it("stays hidden at mount and shows each later change for 2 s", () => {
  vi.useFakeTimers();
  const store = createStore();
  store.set(volumeAtom, 0.5);
  renderTv(<TvVolumeHud />, { store });
  expect(screen.queryByRole("status")).toBeNull();
  act(() => store.set(volumeAtom, 0.55));
  expect(screen.getByRole("status").textContent).toContain("55%");
  act(() => vi.advanceTimersByTime(1500));
  act(() => store.set(volumeAtom, 0.6));
  act(() => vi.advanceTimersByTime(1500));
  expect(screen.getByRole("status").textContent).toContain("60%");
  act(() => vi.advanceTimersByTime(600));
  expect(screen.queryByRole("status")).toBeNull();
});

it("stays hidden when the TV shows its own volume", () => {
  const { store } = renderTv(<TvVolumeHud />);
  act(() => store.set(tvVolumeOnTvAtom, true));
  act(() => store.set(volumeAtom, 0.3));
  act(() => store.set(tvVolumeLockedPingAtom, 1));
  expect(screen.queryByRole("status")).toBeNull();
});

it("shows mute as muted", () => {
  const { store } = renderTv(<TvVolumeHud />);
  act(() => store.set(volumeAtom, 0));
  expect(screen.getByRole("status").hasAttribute("data-muted")).toBe(true);
});

it("explains a locked volume", () => {
  const { store } = renderTv(<TvVolumeHud />);
  act(() => store.set(tvVolumeLockedPingAtom, 1));
  expect(screen.getByRole("status").textContent).toContain(
    "Volume fixed · bit-perfect output",
  );
});

it("never takes focus", () => {
  const { store } = renderTv(<TvVolumeHud />);
  act(() => store.set(volumeAtom, 0.3));
  const status = screen.getByRole("status");
  expect(
    status.querySelector("button, [tabindex], [data-tv-focusable]"),
  ).toBeNull();
  expect(status.closest("[data-tv-modal]")).toBeNull();
  expect(status.parentElement!.className).toContain("pointer-events-none");
});

it("shows the level when a volume command is already at the limit", () => {
  vi.useFakeTimers();
  mockInvoke({ set_volume: () => undefined });
  const store = createStore();
  store.set(volumeAtom, 1);
  renderTv(<TvVolumeHud />, { store });
  const media = renderTvHook(() => useTvMediaCommands(), { store }).result
    .current;
  act(() => media({ kind: "volume", by: 0.05 }));
  expect(screen.getByRole("status").textContent).toContain("100%");
  act(() => store.set(volumeAtom, 0));
  act(() => vi.advanceTimersByTime(2100));
  expect(screen.queryByRole("status")).toBeNull();
  act(() => media({ kind: "volume", by: -0.05 }));
  expect(screen.getByRole("status").hasAttribute("data-muted")).toBe(true);
});

it("explains a cast device's fixed volume and steps in its own step", () => {
  mockInvoke({ set_volume: () => undefined });
  const store = createStore();
  store.set(volumeAtom, 0.5);
  store.set(castTargetAtom, {
    id: "d1",
    name: "Living Room",
    model: null,
    host: "192.168.1.20",
    port: 8009,
  });
  store.set(castVolumeControlAtom, { step: 0.04, fixed: false });
  renderTv(<TvVolumeHud />, { store });
  const media = renderTvHook(() => useTvMediaCommands(), { store }).result
    .current;
  act(() => media({ kind: "volume", by: 0.05 }));
  expect(store.get(volumeAtom)).toBe(0.54);

  act(() => store.set(castVolumeControlAtom, { step: null, fixed: true }));
  act(() => media({ kind: "volume", by: 0.05 }));
  expect(store.get(volumeAtom)).toBe(0.54);
  expect(screen.getByRole("status").textContent).toContain(
    "Volume fixed on Living Room",
  );
});

it("batches the remote's fast-forward while casting into one seek", async () => {
  vi.useFakeTimers();
  const seeks: number[] = [];
  mockInvoke({
    seek_track: (args: { positionSecs: number }) => {
      seeks.push(args.positionSecs);
    },
  });
  const store = createStore();
  store.set(currentTrackAtom, {
    id: 5,
    title: "Song",
    duration: 300,
  } as Track);
  store.set(castTargetAtom, {
    id: "d1",
    name: "Living Room",
    model: null,
    host: "192.168.1.20",
    port: 8009,
  });
  const media = renderTvHook(() => useTvMediaCommands(), { store }).result
    .current;
  act(() => media({ kind: "seek", by: 10 }));
  act(() => media({ kind: "seek", by: 10 }));
  act(() => media({ kind: "seek", by: 10 }));
  expect(seeks).toEqual([]);
  await act(async () => {
    vi.advanceTimersByTime(300);
  });
  expect(seeks).toEqual([30]);
});
