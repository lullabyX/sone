import { useEffect } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, render, screen } from "@testing-library/react";
import { Provider, createStore } from "jotai";
import { eqWindowAtom } from "../atoms/equalizer";
import { tvModeAtom } from "../atoms/tv";
import { maximizedPlayerAtom, selectionPillsAtom } from "../atoms/ui";
import { setupTvTest } from "../components/tv/tvTestUtils";
import { ToastProvider, useToast } from "./ToastContext";

setupTvTest();

let fire: ReturnType<typeof useToast>["showToast"];

function Fire() {
  const { showToast } = useToast();
  useEffect(() => {
    fire = showToast;
  }, [showToast]);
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
    // Its right end there, counted from the middle.
    expect(toasts().style.translate).toBe("min(-50%, calc(-24px - 100%))");
    act(() => store.set(eqWindowAtom, "editor"));
    // The table starts at 395.
    expect(end()).toBe(387);
    act(() => setWindow(1280));
    act(() => void window.dispatchEvent(new Event("resize")));
    expect(end()).toBeGreaterThan(780);
    act(() => store.set(eqWindowAtom, "closed"));
    expect(toasts().style.maxWidth).toBe("");
    expect(toasts().style.translate).toBeFalsy();
  });

  it("follows the zoom", async () => {
    setWindow(1280);
    const store = setup();
    act(() => store.set(eqWindowAtom, "panel"));
    const width = parseInt(toasts().style.maxWidth);
    await act(async () => setWindow(1280, 1.5));
    expect(parseInt(toasts().style.maxWidth)).toBeLessThan(width);
    await act(async () => setWindow(1280, 2));
    expect(isAtTheTop()).toBe(true);
    await act(async () => setWindow(1280));
    expect(parseInt(toasts().style.maxWidth)).toBe(width);
  });

  describe("with several messages", () => {
    const show = (text: string) => act(() => void fire(text, "info", 30000));
    const texts = () =>
      [...toasts().children].map((c) => c.querySelector("span")!.textContent);

    it("shows the newest alone in the editor, low over the pill", () => {
      setWindow(1280);
      const store = setup();
      show("One");
      show("Two");
      act(() => store.set(eqWindowAtom, "panel"));
      expect(texts()).toEqual(["Update available", "One", "Two"]);
      const low = toasts().className;
      act(() => store.set(selectionPillsAtom, 1));
      expect(toasts().className).not.toBe(low);
      act(() => store.set(eqWindowAtom, "editor"));
      expect(texts()).toEqual(["Two"]);
      expect(toasts().className).toBe(low);
    });

    it("shows the newest alone on the title bar", () => {
      setWindow(800, 1.5);
      const store = setup();
      show("One");
      act(() => store.set(eqWindowAtom, "panel"));
      expect(texts()).toEqual(["One"]);
    });

    it("replaces the one before in the same slot, and no other", () => {
      setup();
      const say = (text: string, slot?: string) =>
        act(() => void fire(text, "info", 30000, undefined, slot));
      say("On", "a");
      say("Other");
      say("Off", "a");
      say("Third", "b");
      expect(texts()).toEqual(["Update available", "Other", "Off", "Third"]);
    });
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

describe("the time a message stays", () => {
  const setup = () => {
    vi.useFakeTimers();
    return render(
      <Provider store={createStore()}>
        <ToastProvider>
          <Fire />
        </ToastProvider>
      </Provider>,
    );
  };
  const later = (ms: number) => act(() => vi.advanceTimersByTime(ms));

  it("is counted for each one alone", () => {
    setup();
    act(() => void fire("Short", "info", 1000));
    act(() => void fire("Long", "info", 5000));
    later(999);
    expect(screen.queryByText("Short")).toBeTruthy();
    later(1);
    expect(screen.queryByText("Short")).toBeNull();
    later(3999);
    expect(screen.queryByText("Long")).toBeTruthy();
    later(1);
    expect(screen.queryByText("Long")).toBeNull();
  });

  it("has no end while something loads, also behind a newer one", () => {
    vi.useFakeTimers();
    const store = createStore();
    store.set(eqWindowAtom, "editor");
    render(
      <Provider store={store}>
        <ToastProvider>
          <Fire />
        </ToastProvider>
      </Provider>,
    );
    let dismiss!: () => void;
    act(() => void (dismiss = fire("Loading", "loading")));
    act(() => void fire("Newer", "info", 1000));
    // The editor leaves room for one.
    expect(screen.queryByText("Loading")).toBeNull();
    later(1000);
    expect(screen.queryByText("Newer")).toBeNull();
    later(60000);
    expect(screen.queryByText("Loading")).toBeTruthy();
    act(() => dismiss());
    expect(screen.queryByText("Loading")).toBeNull();
  });

  it("ends with the provider", () => {
    const { unmount } = setup();
    act(() => void fire("Short", "info", 1000));
    expect(vi.getTimerCount()).toBeGreaterThan(0);
    unmount();
    expect(vi.getTimerCount()).toBe(0);
  });
});
