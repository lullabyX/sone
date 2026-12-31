import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { Provider, createStore } from "jotai";
import { ToastProvider } from "../../contexts/ToastContext";
import { PageScrollProvider } from "../../contexts/PageScrollContext";
import { localLibraryAtom, localLoadFailedAtom } from "../../atoms/local";
import {
  currentTrackAtom,
  playbackSourceAtom,
  queueAtom,
  useTrackGainAtom,
} from "../../atoms/playback";
import {
  ALBUM_ID,
  LOCAL,
  localAlbum,
  localLibrary,
  localSong,
} from "../../lib/localLibrary.fixture";
import type { LocalLibrary } from "../../types";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => Promise.resolve({})),
}));
const nav = vi.hoisted(() => ({ navigateToLocal: vi.fn() }));
vi.mock("../../hooks/useNavigation", () => ({ useNavigation: () => nav }));

import LocalAlbumPage from "./LocalAlbumPage";

function setup(library: LocalLibrary | null, albumId = ALBUM_ID) {
  const store = createStore();
  store.set(localLibraryAtom, library);
  const slot = document.body.appendChild(document.createElement("div"));
  const view = render(
    <Provider store={store}>
      <PageScrollProvider element={document.body} overlay={slot}>
        <ToastProvider>
          <LocalAlbumPage albumId={albumId} />
        </ToastProvider>
      </PageScrollProvider>
    </Provider>,
  );
  const row = (title: string) =>
    screen.getByText(title).closest("[data-row-key]") as HTMLElement;
  const rows = () =>
    [...view.container.querySelectorAll("[data-row-key]")].map(
      (r) => r.querySelector(".font-medium")!.textContent,
    );
  return { ...view, store, slot, rows, row };
}
const click = (name: string) =>
  act(async () => {
    fireEvent.click(screen.getByRole("button", { name }));
  });

beforeEach(() => {
  localStorage.clear();
  nav.navigateToLocal.mockReset();
});
afterEach(() => {
  cleanup();
  document.body.innerHTML = "";
});

it("shows the album and its songs in track order", () => {
  const other = localSong(9, { album: { id: LOCAL + 7, title: "Other" } });
  const { container, rows } = setup(
    localLibrary({
      songs: [localSong(2), other, localSong(1)],
      albums: [localAlbum({ duration: 1561 })],
    }),
  );
  expect(screen.getByText("Local album")).toBeTruthy();
  expect(screen.getByRole("heading", { name: "Slow Ferry" })).toBeTruthy();
  expect(screen.getByText("Ada Winter · 2021 · 2 songs · 26 min")).toBeTruthy();
  expect(rows()).toEqual(["Song 1", "Song 2"]);
  expect(screen.getByText("Format")).toBeTruthy();
  expect(screen.queryByText("Album")).toBeNull();
  expect(screen.queryByText(/^Disc/)).toBeNull();
  expect(container.querySelector(".lucide-heart")).toBeNull();
});

it("leaves out a missing year", () => {
  setup(localLibrary({ albums: [localAlbum({ year: undefined })] }));
  expect(screen.getByText("Ada Winter · 2 songs · 7 min")).toBeTruthy();
});

it("names the discs only when there are several", () => {
  const disc = (n: number, volumeNumber: number) =>
    localSong(n, { volumeNumber, trackNumber: 1 });
  const { rows } = setup(localLibrary({ songs: [disc(1, 2), disc(2, 1)] }));
  expect(screen.getByText("Disc 1")).toBeTruthy();
  expect(screen.getByText("Disc 2")).toBeTruthy();
  expect(rows()).toEqual(["Song 2", "Song 1"]);
});

it("plays as an album, at album loudness", async () => {
  const { store } = setup(localLibrary());
  await click("Play");
  expect(store.get(currentTrackAtom)?.id).toBe(LOCAL + 1);
  expect(store.get(queueAtom).map((t) => t.id)).toEqual([LOCAL + 2]);
  expect(store.get(playbackSourceAtom)).toMatchObject({
    type: "local-album",
    id: ALBUM_ID,
    name: "Slow Ferry",
    image: "local:ab",
  });
  expect(store.get(useTrackGainAtom)).toBe(false);
});

it("says when the album is gone and leads back to Local", async () => {
  setup(localLibrary(), LOCAL + 1);
  expect(screen.getByText("This album is no longer here")).toBeTruthy();
  await click("Go to Local");
  expect(nav.navigateToLocal).toHaveBeenCalledExactlyOnceWith();
});

it("waits for the library, and offers another try when it didn't load", () => {
  const { store } = setup(null);
  expect(screen.queryByText("This album is no longer here")).toBeNull();
  act(() => store.set(localLoadFailedAtom, true));
  expect(screen.getByRole("button", { name: "Try again" })).toBeTruthy();
});

describe("a reload during a scan", () => {
  const disc2 = localSong(9, { volumeNumber: 2, trackNumber: 1 });

  it("keeps the selection and an open menu when songs and a disc come in", () => {
    const first = [localSong(2), localSong(3)];
    const { store, slot, rows, row } = setup(localLibrary({ songs: first }));
    fireEvent.click(row("Song 2"), { ctrlKey: true });
    fireEvent.contextMenu(row("Song 3"));
    const menu = screen.getByText("Show in file manager");

    act(() =>
      store.set(
        localLibraryAtom,
        localLibrary({ songs: [...first, disc2, localSong(1)] }),
      ),
    );
    expect(rows()).toEqual(["Song 1", "Song 2", "Song 3", "Song 9"]);
    expect(screen.getByText("Disc 2")).toBeTruthy();
    expect(screen.getByText("Show in file manager")).toBe(menu);
    expect(
      within(slot).getByRole("button", { name: "Play next" }),
    ).toBeTruthy();
    expect(slot.textContent).toMatch(/^1/);
  });

  it("a selected song that is gone leaves the selection", () => {
    const songs = [localSong(1), localSong(2), disc2];
    const { store, slot, row } = setup(localLibrary({ songs }));
    fireEvent.click(row("Song 2"), { ctrlKey: true });
    fireEvent.click(row("Song 9"), { ctrlKey: true });
    expect(slot.textContent).toMatch(/^2/);
    act(() =>
      store.set(localLibraryAtom, localLibrary({ songs: songs.slice(0, 2) })),
    );
    expect(slot.textContent).toMatch(/^1/);
  });
});
