import { act, cleanup, renderHook } from "@testing-library/react";
import { Provider, createStore } from "jotai";
import type { ReactNode } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

let desktopDark: boolean | null = true;
let changed: (event: { payload: boolean }) => void = () => {};
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => Promise.resolve(desktopDark)),
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: (_name: string, cb: typeof changed) => {
    changed = cb;
    return Promise.resolve(() => {});
  },
}));

import { followSystemThemeAtom, themeAtom } from "../atoms/theme";
import { PRESET_THEMES } from "../lib/theme";
import { useSystemTheme } from "./useSystemTheme";

const preset = (name: string) => PRESET_THEMES.find((p) => p.name === name)!;

async function follow(theme: string) {
  const store = createStore();
  store.set(themeAtom, preset(theme));
  store.set(followSystemThemeAtom, true);
  renderHook(() => useSystemTheme(), {
    wrapper: ({ children }: { children: ReactNode }) => (
      <Provider store={store}>{children}</Provider>
    ),
  });
  await act(async () => {});
  return store;
}

beforeEach(() => localStorage.clear());
afterEach(cleanup);

it("swaps with the desktop and keeps the theme picked for each mode", async () => {
  desktopDark = true;
  const store = await follow("Forest");
  expect(store.get(themeAtom).name).toBe("Forest");
  act(() => changed({ payload: false }));
  expect(store.get(themeAtom).name).toBe("Daylight");
  act(() => store.set(themeAtom, preset("Paper")));
  act(() => changed({ payload: true }));
  expect(store.get(themeAtom).name).toBe("Forest");
  act(() => changed({ payload: false }));
  expect(store.get(themeAtom).name).toBe("Paper");
});

it("leaves the theme alone when the desktop does not say", async () => {
  desktopDark = null;
  const store = await follow("Ocean");
  expect(store.get(themeAtom).name).toBe("Ocean");
});
