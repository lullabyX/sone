import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import { Provider, createStore } from "jotai";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn((cmd: string) =>
    cmd === "get_track_lyrics"
      ? Promise.resolve({
          subtitles: "[00:01.00] One\n[00:05.00] Two\n[00:09.00] Three",
          isRightToLeft: false,
        })
      : Promise.resolve(undefined),
  ),
}));

const position = vi.hoisted(() => ({ secs: 0 }));
vi.mock("../lib/playbackPosition", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../lib/playbackPosition")>()),
  getInterpolatedPosition: () => position.secs,
}));

vi.mock("./TidalVideoCover", () => ({
  default: () => <div data-testid="video-cover" />,
}));

import NowPlayingDrawer from "./NowPlayingDrawer";
import { ToastProvider } from "../contexts/ToastContext";
import { currentTrackAtom } from "../atoms/playback";
import {
  drawerOpenAtom,
  drawerTabAtom,
  maximizedPlayerAtom,
  videoCoversAtom,
} from "../atoms/ui";
import type { Track } from "../types";

const track = {
  id: 224002,
  title: "Song",
  duration: 100,
  artist: { id: 2, name: "Artist" },
  artists: [{ id: 2, name: "Artist" }],
  album: { id: 3, title: "Album", cover: "cover", videoCover: "video" },
} as unknown as Track;

function renderDrawer(tab = "queue") {
  const store = createStore();
  store.set(currentTrackAtom, track);
  store.set(videoCoversAtom, true);
  store.set(drawerOpenAtom, true);
  store.set(drawerTabAtom, tab);
  const { container } = render(
    <Provider store={store}>
      <ToastProvider>
        <NowPlayingDrawer />
      </ToastProvider>
    </Provider>,
  );
  return { store, container };
}

const offscreen = (container: HTMLElement) =>
  container.querySelector("[data-offscreen]") !== null;

describe("drawer work while it can't be seen", () => {
  beforeAll(() => {
    Element.prototype.scrollIntoView = vi.fn();
  });
  afterEach(() => {
    cleanup();
    vi.useRealTimers();
    position.secs = 0;
  });

  it("marks the drawer offscreen when closed or under the fullscreen player", () => {
    const { store, container } = renderDrawer();
    expect(offscreen(container)).toBe(false);

    act(() => store.set(drawerOpenAtom, false));
    expect(offscreen(container)).toBe(true);

    act(() => {
      store.set(drawerOpenAtom, true);
      store.set(maximizedPlayerAtom, true);
    });
    expect(offscreen(container)).toBe(true);

    act(() => store.set(maximizedPlayerAtom, false));
    expect(offscreen(container)).toBe(false);
  });

  it("keeps the animated cover through the close slide, then shows the still", () => {
    vi.useFakeTimers();
    const { store } = renderDrawer();
    expect(screen.queryByTestId("video-cover")).not.toBeNull();

    act(() => store.set(drawerOpenAtom, false));
    expect(screen.queryByTestId("video-cover")).not.toBeNull();

    act(() => vi.advanceTimersByTime(250));
    expect(screen.queryByTestId("video-cover")).toBeNull();

    act(() => store.set(drawerOpenAtom, true));
    expect(screen.queryByTestId("video-cover")).not.toBeNull();
  });

  it("stops the animated cover under the fullscreen player", () => {
    vi.useFakeTimers();
    const { store } = renderDrawer();
    act(() => store.set(maximizedPlayerAtom, true));
    act(() => vi.advanceTimersByTime(250));
    expect(screen.queryByTestId("video-cover")).toBeNull();
  });

  it("reopens paused lyrics on the current line, jumping straight to it", async () => {
    position.secs = 1;
    const { store } = renderDrawer("lyrics");
    const one = await screen.findByText("One");
    await waitFor(() => expect(one.className).toContain("font-bold"));

    act(() => store.set(drawerOpenAtom, false));
    position.secs = 9;
    const scrollIntoView = vi.mocked(Element.prototype.scrollIntoView);
    scrollIntoView.mockClear();

    act(() => store.set(drawerOpenAtom, true));
    const three = screen.getByText("Three");
    await waitFor(() => expect(three.className).toContain("font-bold"));
    expect(scrollIntoView.mock.contexts).toContain(three);
    expect(scrollIntoView).toHaveBeenLastCalledWith({
      behavior: "auto",
      block: "center",
    });
  });

  it("still jumps on reopen after a seek while hidden", async () => {
    position.secs = 1;
    const { store } = renderDrawer("lyrics");
    const one = await screen.findByText("One");
    await waitFor(() => expect(one.className).toContain("font-bold"));

    act(() => store.set(drawerOpenAtom, false));
    act(() => {
      window.dispatchEvent(new CustomEvent("playback-seeked", { detail: 5 }));
    });
    await waitFor(() =>
      expect(screen.getByText("Two").className).toContain("font-bold"),
    );
    position.secs = 9;
    const scrollIntoView = vi.mocked(Element.prototype.scrollIntoView);
    scrollIntoView.mockClear();

    act(() => store.set(drawerOpenAtom, true));
    await waitFor(() =>
      expect(screen.getByText("Three").className).toContain("font-bold"),
    );
    expect(scrollIntoView).toHaveBeenLastCalledWith({
      behavior: "auto",
      block: "center",
    });
  });
});
