import { afterEach, beforeEach, expect, it, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { Provider } from "jotai";
import { createRef } from "react";
import { ToastProvider } from "../../contexts/ToastContext";
import { TrackSelectionProvider } from "../../contexts/TrackSelectionContext";
import { manualQueueAtom } from "../../atoms/playback";
import { ALBUM_ID, LOCAL, localSong } from "../../lib/localLibrary.fixture";
import type { Track } from "../../types";
import { mkTrack, signedIn } from "../tv/tvTestUtils";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
const nav = vi.hoisted(() => ({
  navigateToLocalAlbum: vi.fn(),
  navigateToMix: vi.fn(),
}));
vi.mock("../../hooks/useNavigation", () => ({ useNavigation: () => nav }));

import TrackContextMenu from "../TrackContextMenu";

function open(track: Track, rowKey?: string) {
  const store = signedIn(42);
  const onClose = vi.fn();
  render(
    <Provider store={store}>
      <ToastProvider>
        <TrackSelectionProvider scopeId="page">
          <TrackContextMenu
            track={track}
            index={0}
            anchorRef={createRef()}
            cursorPosition={{ x: 1, y: 1 }}
            onClose={onClose}
            rowKey={rowKey}
          />
        </TrackSelectionProvider>
      </ToastProvider>
    </Provider>,
  );
  return { store, onClose };
}

const labels = () =>
  screen
    .getAllByRole("button")
    .map((b) => b.querySelector("span")?.textContent);
const choose = (label: string) =>
  act(async () => {
    fireEvent.click(screen.getByText(label).closest("button")!);
  });

beforeEach(() => {
  invoke.mockReset();
  invoke.mockResolvedValue(undefined);
  nav.navigateToLocalAlbum.mockReset();
});
afterEach(cleanup);

it("offers exactly what works for a local song in a list", () => {
  open(localSong(1), "row");
  expect(labels()).toEqual([
    "Play next",
    "Add to play queue",
    "Go to album",
    "Select",
    "Show in file manager",
  ]);
});

it("has no Select outside a list", () => {
  open(localSong(1));
  expect(labels()).not.toContain("Select");
});

it.each([undefined, { id: 0, title: "", cover: "local:ab" }])(
  "has no Go to album without an album: %j",
  (album) => {
    open(localSong(1, { album }), "row");
    expect(labels()).not.toContain("Go to album");
  },
);

it("leaves the menu of an online song alone", () => {
  open(mkTrack(1), "row");
  expect(labels()).toContain("Share");
  expect(labels()).not.toContain("Show in file manager");
});

it("queues the song with its album as the source", async () => {
  const { store, onClose } = open(localSong(1));
  await choose("Add to play queue");
  await choose("Play next");
  expect(store.get(manualQueueAtom)).toMatchObject([
    { id: LOCAL + 1, _source: { type: "local-album", id: ALBUM_ID } },
    { id: LOCAL + 1 },
  ]);
  expect(onClose).toHaveBeenCalledTimes(2);
});

it("opens the album", async () => {
  open(localSong(1));
  await choose("Go to album");
  expect(nav.navigateToLocalAlbum).toHaveBeenCalledExactlyOnceWith(ALBUM_ID);
});

it("shows the file, and says so when that fails", async () => {
  const { onClose } = open(localSong(1));
  await choose("Show in file manager");
  expect(invoke).toHaveBeenCalledWith("show_local_song", {
    trackId: LOCAL + 1,
  });
  expect(onClose).toHaveBeenCalledTimes(1);
  expect(document.querySelector(".sone-toasts")).toBeNull();

  invoke.mockRejectedValue({ kind: "Io", message: "no" });
  await choose("Show in file manager");
  expect(
    screen.getByText("Couldn't show the song in the file manager"),
  ).toBeTruthy();
});

it("can't queue a song whose drive is gone", () => {
  open(localSong(1, { streamReady: false }), "row");
  for (const label of ["Play next", "Add to play queue"]) {
    expect(screen.getByText(label).closest("button")!.disabled).toBe(true);
  }
  expect(labels()).not.toContain("Select");
});
