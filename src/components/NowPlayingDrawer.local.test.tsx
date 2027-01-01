import { afterEach, beforeEach, expect, it, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { Provider, createStore } from "jotai";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => Promise.resolve(undefined)),
}));
const api = vi.hoisted(() => ({
  getMixItems: vi.fn(async () => ({ tracks: [] })),
  getTrackCredits: vi.fn(async () => []),
  getTrackLyrics: vi.fn(async () => ({})),
  getArtistBio: vi.fn(async () => ""),
}));
vi.mock("../api/tidal", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../api/tidal")>()),
  ...api,
}));

import NowPlayingDrawer from "./NowPlayingDrawer";
import { ToastProvider } from "../contexts/ToastContext";
import {
  currentTrackAtom,
  historyAtom,
  manualQueueAtom,
} from "../atoms/playback";
import { drawerOpenAtom, drawerTabAtom } from "../atoms/ui";
import type { Track } from "../types";

const LOCAL = 2 ** 52;
const local = (n: number): Track => ({
  id: LOCAL + n,
  title: `L${n}`,
  duration: 100,
  artist: { id: 0, name: `Me${n}` },
  album: { id: 0, title: "", cover: "local:ab" },
});
const online = (id: number): Track => ({
  id,
  title: `T${id}`,
  duration: 100,
  artist: { id: 50, name: `A${id}` },
  album: { id: 60, title: `Al${id}` },
});

beforeEach(() => {
  vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockReturnValue(600);
  vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockReturnValue(400);
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  for (const m of Object.values(api)) m.mockClear();
});

function setup(track: Track, tab = "queue") {
  const store = createStore();
  store.set(currentTrackAtom, track);
  store.set(drawerOpenAtom, true);
  store.set(drawerTabAtom, tab);
  store.set(historyAtom, [local(1), online(1)]);
  store.set(manualQueueAtom, [local(2), online(2)]);
  render(
    <Provider store={store}>
      <ToastProvider>
        <NowPlayingDrawer />
      </ToastProvider>
    </Provider>,
  );
  return store;
}

const tab = (name: string) => screen.queryByRole("button", { name });
const row = (title: string) =>
  within(
    screen
      .getAllByText(title)
      .slice(-1)[0]
      .closest<HTMLElement>(".rounded-md")!,
  );

it.each([
  ["lyrics", "Lyrics", api.getTrackLyrics],
  ["credits", "Credits", api.getTrackCredits],
  ["suggested", "Suggested tracks", api.getMixItems],
])(
  "shows the queue for a local song and returns to %s after it",
  async (id, label, request) => {
    const mixes = { TRACK_MIX: "m" };
    const store = setup({ ...online(3), mixes }, id);
    await waitFor(() => expect(request).toHaveBeenCalledTimes(1));

    act(() => store.set(currentTrackAtom, local(3)));
    await act(async () => {});
    for (const hidden of ["Lyrics", "Credits", "Suggested tracks"])
      expect(tab(hidden)).toBeNull();
    expect(screen.getByText("Now playing")).toBeTruthy();
    fireEvent.click(tab("Play queue")!);
    expect(store.get(drawerTabAtom)).toBe(id);
    expect(request).toHaveBeenCalledTimes(1);
    expect(api.getArtistBio).not.toHaveBeenCalledWith(0);

    act(() => store.set(currentTrackAtom, { ...online(4), mixes }));
    await waitFor(() => expect(request).toHaveBeenCalledTimes(2));
    expect(tab(label)!.className).toContain("bg-th-hl-strong");
    expect(screen.queryByText("Now playing")).toBeNull();
  },
);

it("has no heart or links on local rows, and keeps them on the others", () => {
  setup(local(3));
  for (const title of ["L1", "L2", "L3"]) {
    expect(row(title).queryByTitle("Add to Loved Tracks")).toBeNull();
    expect(row(title).getByTitle("More options")).toBeTruthy();
  }
  for (const title of ["T1", "T2"])
    expect(row(title).getByTitle("Add to Loved Tracks")).toBeTruthy();
  expect(row("L2").getByText("Me2").className).not.toContain("cursor-pointer");
  expect(row("T2").getByText("A2").className).toContain("cursor-pointer");
});
