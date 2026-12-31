import { afterEach, beforeEach, expect, it, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";

const win = vi.hoisted(() => ({
  update: (() => {}) as (e: { payload: unknown }) => void,
}));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => Promise.resolve(undefined)),
}));
vi.mock("@tauri-apps/api/event", () => ({
  emitTo: vi.fn(() => Promise.resolve()),
  listen: vi.fn(() => Promise.resolve(() => {})),
}));
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({
    isFullscreen: vi.fn(async () => false),
    isMaximized: vi.fn(async () => false),
    onResized: vi.fn(async () => () => {}),
    listen: vi.fn((_: string, cb: typeof win.update) => {
      win.update = cb;
      return Promise.resolve(() => {});
    }),
  }),
}));

import { emitTo } from "@tauri-apps/api/event";
import MiniPlayer from "./MiniPlayer";
import type { MiniplayerState } from "../hooks/useMiniplayerEmitter";

const LOCAL = 2 ** 52;
const base: MiniplayerState = {
  track: null,
  isLocal: false,
  isPlaying: false,
  position: 0,
  duration: 100,
  isFavorite: false,
  shuffle: false,
  repeat: 0,
  volume: 1,
  playbackSourceLabel: null,
  bitPerfect: false,
  accentColor: "#00FFFF",
};
const local: MiniplayerState = {
  ...base,
  isLocal: true,
  track: {
    id: LOCAL,
    title: "Mine",
    artist: { id: 0, name: "Me" },
    album: { id: 0 },
  },
};
const online: MiniplayerState = {
  ...base,
  track: {
    id: 1,
    title: "Online",
    artist: { id: 2, name: "Artist" },
    album: { id: 3 },
  },
};

const sizes = {
  narrow: { width: 600, height: 80 },
  compact: { width: 400, height: 150 },
  full: { width: 300, height: 400 },
};
let size = sizes.full;

beforeEach(() => {
  vi.stubGlobal(
    "ResizeObserver",
    class {
      constructor(private cb: ResizeObserverCallback) {}
      observe() {
        this.cb([{ contentRect: size }] as never, this as never);
      }
      disconnect() {}
    },
  );
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.mocked(emitTo).mockClear();
});

const commands = () =>
  vi
    .mocked(emitTo)
    .mock.calls.filter(([, event]) => event === "miniplayer-command")
    .map(([, , payload]) => (payload as { action: string }).action);

it.each(["narrow", "compact", "full"] as const)(
  "%s: hides heart and share for a local song and brings them back",
  (tier) => {
    size = sizes[tier];
    const { container } = render(<MiniPlayer />);
    const icon = (name: string) => container.querySelector(`.lucide-${name}`);
    act(() => win.update({ payload: local }));
    expect(icon("heart")).toBeNull();
    expect(icon("share-2")).toBeNull();
    for (const text of ["Mine", "Me"]) {
      const line = screen.getByText(text);
      expect(line.className).not.toMatch(/pointer|underline/);
      fireEvent.click(line);
    }
    expect(commands()).toEqual([]);

    act(() => win.update({ payload: online }));
    expect(icon("heart")).not.toBeNull();
    expect(icon("share-2")).not.toBeNull();
    fireEvent.click(screen.getByText("Online"));
    fireEvent.click(screen.getByText("Artist"));
    expect(commands()).toEqual(["show-album", "show-artist"]);
  },
);

it("links the title of a local song that has an album", () => {
  render(<MiniPlayer />);
  act(() =>
    win.update({
      payload: { ...local, track: { ...local.track!, album: { id: LOCAL } } },
    }),
  );
  fireEvent.click(screen.getByText("Mine"));
  expect(commands()).toEqual(["show-album"]);
});
