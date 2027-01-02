import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const listeners: Record<string, (event: { payload: unknown }) => void> = {};
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({
    listen: (name: string, cb: (event: { payload: unknown }) => void) => {
      listeners[name] = cb;
      return Promise.resolve(() => {});
    },
  }),
}));
vi.mock("@tauri-apps/api/event", () => ({
  emitTo: vi.fn(() => Promise.resolve()),
}));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => Promise.resolve()),
}));

import { useMiniplayerBridge } from "./useMiniplayerBridge";

beforeEach(() => {
  vi.useFakeTimers();
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

it("moves the clock without rendering every frame", () => {
  let renders = 0;
  const { result } = renderHook(() => {
    renders++;
    return useMiniplayerBridge();
  });
  act(() =>
    listeners["miniplayer-state-update"]({
      payload: { track: { id: 1 }, isPlaying: true, position: 10 },
    }),
  );
  renders = 0;
  // One act per frame: a single one would batch every update into one render.
  for (let i = 0; i < 125; i++) act(() => vi.advanceTimersByTime(16));
  expect(result.current.displayPosition).toBeCloseTo(12, 1);
  expect(renders).toBeLessThanOrEqual(8);
});
