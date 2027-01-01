import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import { Provider, createStore } from "jotai";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(() => Promise.resolve(() => {})),
}));
vi.mock("@tauri-apps/api/webviewWindow", () => ({
  WebviewWindow: { getByLabel: vi.fn(async () => null) },
}));
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({
    setFullscreen: vi.fn(() => Promise.resolve()),
    isFullscreen: vi.fn(() => Promise.resolve(false)),
  }),
}));
vi.mock("./SignalPathPanel", () => ({ default: () => null }));

import { invoke } from "@tauri-apps/api/core";
import MaximizedPlayer from "./MaximizedPlayer";
import { ToastProvider } from "../contexts/ToastContext";
import { currentTrackAtom } from "../atoms/playback";
import { maximizedLyricsAtom } from "../atoms/ui";
import type { Track } from "../types";

const LOCAL = 2 ** 52;
const local = (cover?: string): Track => ({
  id: LOCAL,
  title: "Mine",
  duration: 100,
  artist: { id: 0, name: "Me" },
  album: { id: 0, title: "", cover },
});
const online: Track = {
  id: 1,
  title: "Online",
  duration: 100,
  artist: { id: 2, name: "Artist" },
  album: { id: 3, title: "Album", cover: "aa-bb" },
};

const backdrops: string[] = [];
const drawn = vi.fn();
let coverFails = false;

beforeEach(() => {
  backdrops.length = 0;
  drawn.mockClear();
  coverFails = false;
  vi.mocked(invoke).mockClear();
  vi.mocked(invoke).mockImplementation(async (cmd) => {
    if (cmd === "get_track_lyrics") return {};
    if (cmd !== "get_image_bytes") return undefined;
    if (coverFails) throw new Error("gone");
    return new ArrayBuffer(8);
  });
  URL.createObjectURL = vi.fn(() => "blob:cover");
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation(((
    kind: string,
  ) =>
    kind === "2d"
      ? {
          drawImage: drawn,
          getImageData: () => ({ data: new Uint8ClampedArray(4) }),
          putImageData: () => {},
        }
      : null) as never);
  vi.stubGlobal(
    "Image",
    class {
      width = 10;
      height = 10;
      onload?: () => void;
      set src(value: string) {
        backdrops.push(value);
        queueMicrotask(() => this.onload?.());
      }
    },
  );
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

async function setup(track: Track, lyrics = false) {
  const store = createStore();
  store.set(currentTrackAtom, track);
  store.set(maximizedLyricsAtom, lyrics);
  const { container } = render(
    <Provider store={store}>
      <ToastProvider>
        <MaximizedPlayer />
      </ToastProvider>
    </Provider>,
  );
  await act(async () => {});
  return {
    store,
    container,
    heart: () => container.querySelector(".lucide-heart"),
    canvas: () => container.querySelector("canvas")!,
    blurred: () => container.querySelector('[class*="blur-[12px]"]') !== null,
  };
}

const lyricsRequests = () =>
  vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === "get_track_lyrics");

it("has no heart or lyrics for a local song and restores them after it", async () => {
  const { store, container, heart } = await setup(local(), true);
  expect(heart()).toBeNull();
  expect(screen.queryByTitle("Lyrics")).toBeNull();
  expect(lyricsRequests()).toHaveLength(0);
  expect(container.querySelector(".z-10.flex-col.justify-center")).toBeTruthy();

  act(() => store.set(currentTrackAtom, online));
  await act(async () => {});
  expect(heart()).not.toBeNull();
  expect(screen.getByTitle("Lyrics").className).toContain("text-th-accent");
  expect(lyricsRequests()).toHaveLength(1);
  expect(container.querySelector(".z-10.flex-col.justify-center")).toBeNull();
});

it("loads a local backdrop from SONE and an online one from its address", async () => {
  const { store } = await setup(local("local:one"));
  expect(invoke).toHaveBeenCalledWith("get_image_bytes", {
    url: "local:one/320",
  });
  await waitFor(() => expect(backdrops).toEqual(["blob:cover"]));
  await waitFor(() => expect(drawn).toHaveBeenCalled());

  act(() => store.set(currentTrackAtom, online));
  expect(backdrops[backdrops.length - 1]).toBe(
    "https://resources.tidal.com/images/aa/bb/320x320.jpg?blur=1",
  );
});

it("clears the backdrop for a song without a cover and keeps it sharp", async () => {
  const { store, canvas, blurred } = await setup(online);
  await waitFor(() => expect(drawn).toHaveBeenCalled());
  act(() => store.set(currentTrackAtom, local()));
  expect(canvas().width).toBe(0);
  expect(blurred()).toBe(false);
});

it("treats a local cover that can't be read as no cover", async () => {
  coverFails = true;
  const { canvas, blurred } = await setup(local("local:gone"));
  await waitFor(() => expect(canvas().width).toBe(0));
  expect(blurred()).toBe(false);
});

it("keeps blurring an online cover until the large one is there", async () => {
  coverFails = true;
  const { blurred } = await setup({
    ...online,
    album: { id: 3, title: "Album", cover: "cc-dd" },
  });
  expect(blurred()).toBe(true);
});
