import { useEffect } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, render, screen } from "@testing-library/react";
import { Provider, createStore } from "jotai";
import { eqWindowAtom } from "../atoms/equalizer";
import { tvModeAtom } from "../atoms/tv";
import { maximizedPlayerAtom } from "../atoms/ui";
import { setupTvTest } from "../components/tv/tvTestUtils";
import { ToastProvider, useToast } from "./ToastContext";

setupTvTest();

function Fire() {
  const { showToast } = useToast();
  useEffect(() => {
    showToast("Update available", "info", 30000, {
      label: "View release",
      onClick: () => {},
    });
  }, [showToast]);
  return null;
}

it("has no buttons in TV mode, and sits above TV overlays", () => {
  const store = createStore();
  store.set(tvModeAtom, true);
  render(
    <Provider store={store}>
      <ToastProvider>
        <Fire />
      </ToastProvider>
    </Provider>,
  );
  expect(screen.getByText("Update available")).toBeTruthy();
  expect(screen.queryAllByRole("button")).toHaveLength(0);
  expect(document.querySelector(".sone-toasts")!.className).toContain(
    "z-[10001]",
  );
});

it("keeps the action and close buttons on the desktop", () => {
  render(
    <Provider store={createStore()}>
      <ToastProvider>
        <Fire />
      </ToastProvider>
    </Provider>,
  );
  expect(screen.getAllByRole("button")).toHaveLength(2);
  expect(document.querySelector(".sone-toasts")!.className).toContain(
    "z-[9900]",
  );
});

it("keeps a loading toast up until it is dismissed", () => {
  vi.useFakeTimers();
  let dismiss!: () => void;
  function Load() {
    const { showToast } = useToast();
    useEffect(() => {
      dismiss = showToast("Loading the rest", "loading");
    }, [showToast]);
    return null;
  }
  render(
    <Provider store={createStore()}>
      <ToastProvider>
        <Load />
      </ToastProvider>
    </Provider>,
  );
  act(() => vi.advanceTimersByTime(60000));
  expect(screen.getByText("Loading the rest")).toBeTruthy();
  act(() => dismiss());
  expect(screen.queryByText("Loading the rest")).toBeNull();
  vi.useRealTimers();
});

describe("beside other windows", () => {
  const normalWidth = window.innerWidth;
  const setWindow = (width: number, zoom = 1) => {
    window.innerWidth = width;
    document.documentElement.style.zoom = String(zoom);
  };
  afterEach(() => setWindow(normalWidth));

  function setup() {
    const store = createStore();
    render(
      <Provider store={store}>
        <ToastProvider>
          <Fire />
          <p data-testid="app" />
        </ToastProvider>
      </Provider>,
    );
    return store;
  }
  const toasts = () => document.querySelector<HTMLElement>(".sone-toasts")!;
  const isAtTheTop = () => !toasts().className.includes("bottom-");

  it("shows in the fullscreen player, clear of its buttons", () => {
    const store = setup();
    act(() => store.set(maximizedPlayerAtom, true));
    expect(toasts().className).toContain("z-[10000]");
    expect(isAtTheTop()).toBe(true);
    act(() => store.set(maximizedPlayerAtom, false));
    expect(toasts().className).toContain("z-[9900]");
    expect(isAtTheTop()).toBe(false);
  });

  it("stays below the dialogs that are as high", () => {
    setup();
    const app = screen.getByTestId("app");
    expect(
      toasts().compareDocumentPosition(app) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
  });

  it("ends before the equalizer's controls, and stays where it is with room", () => {
    setWindow(800);
    const store = setup();
    // It starts 16 px from the left.
    const end = () => parseInt(toasts().style.maxWidth) + 16;
    act(() => store.set(eqWindowAtom, "panel"));
    // The panel starts at 384.
    expect(end()).toBe(376);
    act(() => store.set(eqWindowAtom, "editor"));
    // The table starts at 395.
    expect(end()).toBe(387);
    act(() => setWindow(1280));
    act(() => void window.dispatchEvent(new Event("resize")));
    expect(end()).toBeGreaterThan(780);
    act(() => store.set(eqWindowAtom, "closed"));
    expect(toasts().style.maxWidth).toBe("");
  });

  it("goes to the title bar if there is no room at that zoom", () => {
    setWindow(800, 1.5);
    const store = setup();
    act(() => store.set(eqWindowAtom, "panel"));
    expect(isAtTheTop()).toBe(true);
    act(() => store.set(eqWindowAtom, "editor"));
    expect(isAtTheTop()).toBe(true);
    act(() => store.set(eqWindowAtom, "closed"));
    expect(isAtTheTop()).toBe(false);
  });
});
