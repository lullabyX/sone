import { afterEach, expect, it, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { Provider, createStore } from "jotai";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => Promise.resolve(undefined)),
}));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => ({}) }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(() => Promise.resolve(() => {})),
}));
vi.mock("./SignalPathPanel", () => ({ default: () => null }));

import PlayerBar from "./PlayerBar";
import { ToastProvider } from "../contexts/ToastContext";
import { currentViewAtom } from "../atoms/navigation";
import { currentTrackAtom, streamInfoAtom } from "../atoms/playback";
import { drawerOpenAtom, drawerTabAtom } from "../atoms/ui";
import type { Track } from "../types";

const LOCAL = 2 ** 52;
const local: Track = {
  id: LOCAL,
  title: "Mine",
  duration: 100,
  artist: { id: 0, name: "Me" },
  album: { id: 0, title: "" },
  audioQuality: "LOCAL",
};
const online: Track = {
  id: 1,
  title: "Online",
  duration: 100,
  artist: { id: 2, name: "Artist" },
  album: { id: 3, title: "Album" },
};

afterEach(cleanup);

const hiRes = {
  url: "u",
  codec: "flac",
  audioQuality: "HI_RES_LOSSLESS",
  bitDepth: 24,
  sampleRate: 96000,
};

function setup(track: Track) {
  const store = createStore();
  store.set(currentTrackAtom, track);
  store.set(streamInfoAtom, { ...hiRes, audioQuality: "LOCAL" });
  const { container } = render(
    <Provider store={store}>
      <ToastProvider>
        <PlayerBar />
      </ToastProvider>
    </Provider>,
  );
  const heart = () => container.querySelector(".lucide-heart");
  return { store, heart };
}

it("hides the heart and Lyrics for a local song and brings them back", () => {
  const { store, heart } = setup(local);
  expect(heart()).toBeNull();
  expect(screen.queryByTitle("Lyrics")).toBeNull();
  expect(screen.getByTitle("More options")).toBeTruthy();
  expect(screen.getByText(/24-BIT/)).toBeTruthy();
  expect(screen.getByText("LOCAL")).toBeTruthy();

  // The stream of the song before it, while a local one starts.
  act(() => store.set(streamInfoAtom, hiRes));
  expect(screen.queryByText(/24-BIT/)).toBeNull();
  expect(screen.getByText("LOCAL")).toBeTruthy();

  act(() => store.set(currentTrackAtom, online));
  expect(heart()).not.toBeNull();
  expect(screen.getByTitle("Lyrics")).toBeTruthy();
});

it("links the title only when the song has an album", () => {
  const { store } = setup(local);
  const before = store.get(currentViewAtom);
  expect(screen.getByText("Mine").className).not.toMatch(/pointer|underline/);
  expect(screen.getByText("Me").className).not.toMatch(/pointer|underline/);
  fireEvent.click(screen.getByText("Mine"));
  expect(store.get(currentViewAtom)).toBe(before);

  act(() =>
    store.set(currentTrackAtom, {
      ...local,
      album: { id: LOCAL + 7, title: "Al" },
    }),
  );
  fireEvent.click(screen.getByText("Mine"));
  expect(store.get(currentViewAtom)).toMatchObject({ type: "localAlbum" });

  act(() => store.set(currentTrackAtom, online));
  expect(screen.getByText("Online").className).toContain("cursor-pointer");
  expect(screen.getByText("Artist").className).toContain("cursor-pointer");
});

it("treats an open drawer as the queue without losing the chosen tab", () => {
  const { store } = setup(online);
  act(() => {
    store.set(drawerOpenAtom, true);
    store.set(drawerTabAtom, "lyrics");
  });
  const accent = (title: string) =>
    screen.getByTitle(title).className.includes("text-th-accent");
  expect(accent("Lyrics")).toBe(true);
  expect(accent("Play queue")).toBe(false);

  act(() => store.set(currentTrackAtom, local));
  expect(accent("Play queue")).toBe(true);
  fireEvent.click(screen.getByTitle("Play queue"));
  expect(store.get(drawerOpenAtom)).toBe(false);
  expect(store.get(drawerTabAtom)).toBe("lyrics");
});
