import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { act, cleanup, renderHook, screen } from "@testing-library/react";
import { Provider, createStore } from "jotai";
import type { PropsWithChildren } from "react";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

import { receiveEqStateAtom, shownEqStateAtom } from "../../atoms/equalizer";
import { tvModeAtom } from "../../atoms/tv";
import { ToastProvider } from "../../contexts/ToastContext";
import { eqState } from "./testState";
import { useUndoToast } from "./useUndoToast";

beforeEach(() => void vi.useFakeTimers());
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

function setup() {
  const store = createStore();
  let rev = 0;
  /** The backend's newest step, and those that still work. */
  const steps = (newest: number, ...works: number[]) =>
    act(() =>
      store.set(
        receiveEqStateAtom,
        eqState({ rev: ++rev, undo: { newest, works } }),
      ),
    );
  steps(0);
  const wrapper = ({ children }: PropsWithChildren) => (
    <Provider store={store}>
      <ToastProvider>{children}</ToastProvider>
    </Provider>
  );
  const { result } = renderHook(() => useUndoToast(), { wrapper });
  return {
    store,
    steps,
    offer: (...args: Parameters<typeof result.current>) =>
      act(() => result.current(...args)),
  };
}
const messages = () =>
  [...document.querySelectorAll(".sone-toasts span")].map((e) => e.textContent);
const undos = () => screen.queryAllByRole("button", { name: "Undo" }).length;

it("goes when its step can't be undone any more", () => {
  const { offer, steps } = setup();
  steps(1, 1);
  offer("Reset", 1);
  expect(messages()).toEqual(["Reset"]);
  steps(1);
  expect(messages()).toEqual([]);
});

it("doesn't go before the state knows its step", () => {
  const { offer, steps } = setup();
  offer("Reset", 1);
  steps(0);
  expect(messages()).toEqual(["Reset"]);
  steps(1, 1);
  expect(messages()).toEqual(["Reset"]);
  steps(2, 2);
  expect(messages()).toEqual([]);
});

it("doesn't come at all if the state says so already", () => {
  const { offer, steps } = setup();
  steps(2, 2);
  offer("Reset", 1);
  expect(messages()).toEqual([]);
});

it("is there for a removal and one other step at once", () => {
  const { offer, steps } = setup();
  steps(1, 1);
  offer("Removed A", 1, "removal");
  steps(2, 1, 2);
  offer("Reset", 2);
  steps(3, 1, 3);
  offer("Dots centered", 3);
  expect(messages()).toEqual(["Removed A", "Dots centered"]);
  expect(undos()).toBe(2);
  steps(4, 4, 3);
  offer("Removed B", 4, "removal");
  expect(messages()).toEqual(["Dots centered", "Removed B"]);
  steps(4, 4);
  expect(messages()).toEqual(["Removed B"]);
});

it("goes unseen in TV mode too", () => {
  const { store, offer, steps } = setup();
  steps(1, 1);
  offer("Reset", 1);
  act(() => store.set(tvModeAtom, true));
  steps(1);
  act(() => store.set(tvModeAtom, false));
  expect(messages()).toEqual([]);
});

it("renders nothing else again", () => {
  const { store, steps } = setup();
  const shown = store.get(shownEqStateAtom);
  steps(1, 1);
  expect(store.get(shownEqStateAtom)).toBe(shown);
});
