import { afterEach, beforeEach, expect, it, vi } from "vitest";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { Provider, createStore } from "jotai";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => Promise.resolve(undefined)),
}));

import NowPlayingDrawer from "./NowPlayingDrawer";
import { ToastProvider } from "../contexts/ToastContext";
import { currentViewAtom } from "../atoms/navigation";
import {
  currentTrackAtom,
  manualQueueAtom,
  playbackSourceAtom,
  queueAtom,
} from "../atoms/playback";
import { drawerOpenAtom, drawerTabAtom } from "../atoms/ui";
import type { Track } from "../types";

const mk = (id: number): Track => ({
  id,
  title: `T${id}`,
  duration: 180,
  artist: { id: 1, name: "Artist" },
});

beforeEach(() => {
  vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockReturnValue(600);
  vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockReturnValue(400);
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const sources = [
  {
    source: { type: "local", id: "local", name: "Local" },
    view: { type: "local" },
  },
  {
    source: { type: "local-album", id: 2 ** 52 + 7, name: "Mine" },
    view: { type: "localAlbum", albumId: 2 ** 52 + 7 },
  },
];
const cases = sources.flatMap((s) => [
  { ...s, place: "the queue's header", manual: [] },
  { ...s, place: "the header below queued songs", manual: [mk(9)] },
]);

it.each(cases)(
  "$place opens the page of a $source.type source",
  async ({ source, view, manual }) => {
    const store = createStore();
    store.set(currentTrackAtom, mk(5));
    store.set(playbackSourceAtom, { ...source, tracks: [] });
    store.set(queueAtom, [mk(1), mk(2)]);
    store.set(manualQueueAtom, manual);
    store.set(drawerOpenAtom, true);
    store.set(drawerTabAtom, "queue");
    render(
      <Provider store={store}>
        <ToastProvider>
          <NowPlayingDrawer />
        </ToastProvider>
      </Provider>,
    );
    const label = await screen.findByText(/Next up from/);
    fireEvent.click(within(label).getByRole("button", { name: source.name }));
    expect(store.get(currentViewAtom)).toMatchObject(view);
  },
);
