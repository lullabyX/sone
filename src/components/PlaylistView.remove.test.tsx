import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { Provider } from "jotai";
import { invoke } from "@tauri-apps/api/core";
import { ToastProvider } from "../contexts/ToastContext";
import { PageScrollProvider } from "../contexts/PageScrollContext";
import { trackSortPrefsAtom } from "../atoms/favorites";
import type { Track } from "../types";
import { deferred, mkTrack, range, signedIn } from "./tv/tvTestUtils";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => Promise.resolve(undefined)),
}));

vi.mock("../hooks/useNavigation", () => ({
  useNavigation: () => ({
    navigateToAlbum: vi.fn(),
    navigateToArtist: vi.fn(),
  }),
}));

const api = vi.hoisted(() => ({
  getPlaylistDetails: vi.fn(),
  getPlaylistTracksPage: vi.fn(),
  getPlaylistRecommendations: vi.fn(),
  invalidateCache: vi.fn(),
}));

vi.mock("../api/tidal", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../api/tidal")>()),
  ...api,
}));

import PlaylistView from "./PlaylistView";

class StubResizeObserver {
  constructor(private cb: (entries: unknown[], obs: unknown) => void) {}
  observe() {
    this.cb([{ borderBoxSize: [{ inlineSize: 800, blockSize: 480 }] }], this);
  }
  disconnect() {}
  unobserve() {}
}

let intersections: ((entries: { isIntersecting: boolean }[]) => void)[];
class StubIntersectionObserver {
  constructor(cb: (entries: { isIntersecting: boolean }[]) => void) {
    intersections.push(cb);
  }
  observe() {}
  disconnect() {}
  unobserve() {}
  takeRecords() {
    return [];
  }
}

const song = (id: number, title: string, itemUuid = `entry-${id}`): Track =>
  mkTrack(id, { title, itemUuid });

/** Serves `entries` (the playlist in its own order) a page at a time. */
function serve(entries: Track[]) {
  api.getPlaylistTracksPage.mockImplementation(
    (_id: string, offset: number, limit: number) =>
      Promise.resolve({
        items: entries.slice(offset, offset + limit),
        totalNumberOfItems: entries.length,
        offset,
        limit,
      }),
  );
}

const removals = () =>
  vi
    .mocked(invoke)
    .mock.calls.filter(([c]) => c === "remove_track_from_playlist")
    .map(([, args]) => args);

let scroller: HTMLElement;

/** jsdom has no layout: the scroller's viewport is faked so the virtualized
 *  rows render. */
function fakeViewport(el: HTMLElement, height: number) {
  Object.defineProperty(el, "clientHeight", { get: () => height });
  Object.defineProperty(el, "offsetHeight", { get: () => height });
  el.getBoundingClientRect = () =>
    ({ top: 0, left: 0, width: 800, height }) as DOMRect;
}

function renderPlaylist(store = signedIn(42)) {
  return render(
    <Provider store={store}>
      <PageScrollProvider element={scroller}>
        <ToastProvider>
          <PlaylistView playlistId="p" onBack={vi.fn()} />
        </ToastProvider>
      </PageScrollProvider>
    </Provider>,
  );
}

const filterInput = () =>
  screen.getByPlaceholderText("Filter playlist on title, artist or album");

async function filter(text: string) {
  const input = filterInput();
  fireEvent.focus(input);
  fireEvent.change(input, { target: { value: text } });
}

async function removeRow(row: HTMLElement) {
  fireEvent.click(within(row).getByTitle("More options"));
  await act(async () => {
    fireEvent.click(await screen.findByText("Remove from playlist"));
  });
}

const rowsTitled = (title: string) =>
  screen
    .queryAllByText(title)
    .map((el) => el.closest("[data-index]") as HTMLElement)
    .filter(Boolean);

describe("PlaylistView remove from playlist", () => {
  beforeEach(() => {
    for (const m of Object.values(api)) m.mockReset();
    vi.mocked(invoke).mockClear();
    intersections = [];
    scroller = document.createElement("div");
    document.body.appendChild(scroller);
    fakeViewport(scroller, 480);
    vi.stubGlobal("ResizeObserver", StubResizeObserver);
    vi.stubGlobal("IntersectionObserver", StubIntersectionObserver);
    api.getPlaylistDetails.mockResolvedValue({
      uuid: "p",
      title: "P",
      numberOfTracks: 3,
      creator: { id: 42 },
    });
    api.getPlaylistRecommendations.mockResolvedValue({ items: [] });
  });

  afterEach(() => {
    cleanup();
    scroller.remove();
    vi.unstubAllGlobals();
    localStorage.clear();
  });

  it("a filtered list removes the chosen entry, not the one at its row number", async () => {
    serve([song(1, "Alpha"), song(2, "Beta"), song(3, "Gamma")]);
    renderPlaylist();
    await screen.findByText("Gamma");

    await filter("Gamma");
    await waitFor(() => expect(screen.queryByText("Alpha")).toBeNull());
    await removeRow(rowsTitled("Gamma")[0]);

    expect(removals()).toEqual([
      {
        playlistId: "p",
        entry: { trackId: 3, itemId: "entry-3" },
      },
    ]);
    await waitFor(() => expect(screen.queryByText("Gamma")).toBeNull());
    fireEvent.change(filterInput(), { target: { value: "" } });
    await screen.findByText("Alpha");
    expect(screen.getByText("Beta")).toBeTruthy();
  });

  it("keeps a song that is in the playlist twice, and removes the copy that was chosen", async () => {
    // The second copy is on the second page, the one the old dedup dropped.
    const first = range(100).map((i) =>
      i === 3 ? song(7, "Dup Song", "first-copy") : song(1000 + i, `Song ${i}`),
    );
    serve([...first, song(7, "Dup Song", "second-copy")]);
    const errors = vi.spyOn(console, "error");
    renderPlaylist();
    await screen.findByText("Song 0");

    await filter("Dup");
    await waitFor(() => expect(rowsTitled("Dup Song")).toHaveLength(2));
    await removeRow(rowsTitled("Dup Song")[1]);

    expect(removals()).toEqual([
      {
        playlistId: "p",
        entry: { trackId: 7, itemId: "second-copy" },
      },
    ]);
    await waitFor(() => expect(rowsTitled("Dup Song")).toHaveLength(1));
    // The copy left is the first one, still at its own position.
    expect(within(rowsTitled("Dup Song")[0]).getByText("4")).toBeTruthy();
    expect(
      errors.mock.calls.some((args) => String(args[0]).includes("same key")),
    ).toBe(false);
    errors.mockRestore();
  });

  it("a sorted list removes the chosen entry by its id", async () => {
    const store = signedIn(42);
    store.set(trackSortPrefsAtom, { p: { order: "NAME", direction: "ASC" } });
    // As the server returns it, sorted by title.
    serve([song(1, "Alpha"), song(3, "Beta"), song(2, "Gamma")]);
    renderPlaylist(store);
    await screen.findByText("Beta");
    expect(api.getPlaylistTracksPage).toHaveBeenCalledWith(
      "p",
      0,
      100,
      "NAME",
      "ASC",
    );

    await removeRow(rowsTitled("Beta")[0]);

    expect(removals()).toEqual([
      { playlistId: "p", entry: { trackId: 3, itemId: "entry-3" } },
    ]);
    await waitFor(() => expect(screen.queryByText("Beta")).toBeNull());
    expect(screen.getByText("Alpha")).toBeTruthy();
    expect(screen.getByText("Gamma")).toBeTruthy();
  });

  it("a page loaded by scrolling and by the filter's background fetch at once is added once", async () => {
    const entries = range(150).map((i) => song(i + 1, `Song ${i}`));
    const pageAt100 = [deferred<unknown>(), deferred<unknown>()];
    let pending = 0;
    api.getPlaylistTracksPage.mockImplementation(
      (_id: string, offset: number, limit: number) => {
        const page = {
          items: entries.slice(offset, offset + limit),
          totalNumberOfItems: entries.length,
          offset,
          limit,
        };
        if (offset === 100) {
          const d = pageAt100[pending++];
          return d.promise.then(() => page);
        }
        return Promise.resolve(page);
      },
    );
    renderPlaylist();
    await screen.findByText("Song 0");

    // Scrolling reaches the end of the first page...
    act(() => intersections.forEach((cb) => cb([{ isIntersecting: true }])));
    // ...while the filter starts fetching the rest from the same offset.
    fireEvent.focus(filterInput());
    await waitFor(() => expect(pending).toBeGreaterThan(0));
    await act(() => new Promise((r) => setTimeout(r, 10)));
    await act(async () => {
      pageAt100[0].resolve(undefined);
      pageAt100[1].resolve(undefined);
    });

    await filter("Song 120");
    await waitFor(() => expect(rowsTitled("Song 120")).toHaveLength(1));
    expect(within(rowsTitled("Song 120")[0]).getByText("121")).toBeTruthy();
    // The filter waits for the scroll's request instead of repeating it.
    expect(pending).toBe(1);
  });
});
