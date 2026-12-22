import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { mockInvoke, setupTvTest } from "./tvTestUtils";
import { useTvGamepad } from "./useTvGamepad";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

setupTvTest();
const padObj = (pressed: number[]) => ({
  connected: true,
  mapping: "standard",
  buttons: Array.from({ length: 17 }, (_, i) => ({
    pressed: pressed.includes(i),
  })),
  axes: [0, 0],
});
let current: ReturnType<typeof padObj>;
let seen: [string, string, boolean][];
const spy = (e: KeyboardEvent) => seen.push([e.type, e.key, e.repeat]);
beforeEach(() => {
  vi.useFakeTimers({
    toFake: [
      "requestAnimationFrame",
      "cancelAnimationFrame",
      "performance",
      "Date",
    ],
  });
  seen = [];
  current = padObj([]);
  Object.defineProperty(navigator, "getGamepads", {
    value: vi.fn(() => [current]),
    configurable: true,
  });
  window.addEventListener("keydown", spy);
  window.addEventListener("keyup", spy);
});
afterEach(() => {
  window.removeEventListener("keydown", spy);
  window.removeEventListener("keyup", spy);
  delete (navigator as { getGamepads?: unknown }).getGamepads;
});
it("repeats a held d-pad, then releases it", () => {
  renderHook(() => useTvGamepad(true));
  current = padObj([13]);
  act(() => {
    window.dispatchEvent(new Event("gamepadconnected"));
    vi.advanceTimersByTime(20);
  });
  act(() => vi.advanceTimersByTime(400 + 120));
  expect(seen).toEqual([
    ["keydown", "ArrowDown", false],
    ["keydown", "ArrowDown", true],
    ["keydown", "ArrowDown", true],
  ]);
  current = padObj([]);
  act(() => vi.advanceTimersByTime(500));
  expect(seen.slice(3)).toEqual([["keyup", "ArrowDown", false]]);
});
it("repeats a held trigger's volume step", () => {
  renderHook(() => useTvGamepad(true));
  current = padObj([7]);
  act(() => {
    window.dispatchEvent(new Event("gamepadconnected"));
    vi.advanceTimersByTime(20);
  });
  act(() => vi.advanceTimersByTime(400 + 120));
  expect(seen).toEqual([
    ["keydown", "AudioVolumeUp", false],
    ["keydown", "AudioVolumeUp", true],
    ["keydown", "AudioVolumeUp", true],
  ]);
});
it("releases held keys on unmount", () => {
  const { unmount } = renderHook(() => useTvGamepad(true));
  current = padObj([0]);
  act(() => {
    window.dispatchEvent(new Event("gamepadconnected"));
    vi.advanceTimersByTime(20);
  });
  unmount();
  expect(seen).toEqual([
    ["keydown", "Enter", false],
    ["keyup", "Enter", false],
  ]);
});
it("does nothing without gamepad support", () => {
  delete (navigator as { getGamepads?: unknown }).getGamepads;
  const add = vi.spyOn(window, "addEventListener");
  renderHook(() => useTvGamepad(true));
  expect(add).not.toHaveBeenCalledWith("gamepadconnected", expect.anything());
  add.mockRestore();
});

async function pressOnce(button: number): Promise<string[]> {
  renderHook(() => useTvGamepad(true));
  await act(async () => {});
  current = padObj([button]);
  act(() => {
    window.dispatchEvent(new Event("gamepadconnected"));
    vi.advanceTimersByTime(20);
  });
  return seen.filter(([type]) => type === "keydown").map(([, key]) => key);
}
it("asks for the WebKitGTK version once per session", async () => {
  mockInvoke({ get_webkit_version: () => [2, 52, 6] });
  await pressOnce(0);
  expect(
    vi.mocked(invoke).mock.calls.filter((c) => c[0] === "get_webkit_version"),
  ).toEqual([["get_webkit_version"]]);
});
const activityReports = () =>
  vi.mocked(invoke).mock.calls.filter((c) => c[0] === "report_user_activity")
    .length;
it("reports a press as user activity, at most every 10 s", async () => {
  mockInvoke({
    get_webkit_version: () => [2, 54, 4],
    report_user_activity: () => undefined,
  });
  await pressOnce(13);
  await act(async () => {});
  expect(activityReports()).toBe(1);
  current = padObj([]);
  act(() => vi.advanceTimersByTime(100));
  current = padObj([12]);
  act(() => vi.advanceTimersByTime(5_000));
  expect(activityReports()).toBe(1);
  current = padObj([]);
  act(() => vi.advanceTimersByTime(5_000));
  current = padObj([12]);
  act(() => vi.advanceTimersByTime(100));
  await act(async () => {});
  expect(activityReports()).toBe(2);
});
it("reports nothing while no button is held", async () => {
  mockInvoke({ get_webkit_version: () => [2, 54, 4] });
  renderHook(() => useTvGamepad(true));
  act(() => {
    window.dispatchEvent(new Event("gamepadconnected"));
    vi.advanceTimersByTime(30_000);
  });
  await act(async () => {});
  expect(activityReports()).toBe(0);
});
it("plays and pauses from the top face button on WebKitGTK 2.52 (its 2)", async () => {
  mockInvoke({ get_webkit_version: () => [2, 52, 6] });
  expect(await pressOnce(2)).toEqual(["MediaPlayPause"]);
});
it("opens the action menu from the left face button on WebKitGTK 2.52 (its 3)", async () => {
  mockInvoke({ get_webkit_version: () => [2, 52, 6] });
  expect(await pressOnce(3)).toEqual(["ContextMenu"]);
});
it("plays and pauses from the top face button on WebKitGTK 2.54.4 (standard 3)", async () => {
  mockInvoke({ get_webkit_version: () => [2, 54, 4] });
  expect(await pressOnce(3)).toEqual(["MediaPlayPause"]);
});
it("uses the standard order when the version can't be read", async () => {
  mockInvoke({});
  expect(await pressOnce(3)).toEqual(["MediaPlayPause"]);
});
