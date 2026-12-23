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
import { __resetPlaylistEditsForTests } from "../lib/playlistEdits";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => Promise.resolve(undefined)),
}));

vi.mock("../hooks/useNavigation", () => ({
  useNavigation: () => ({
    navigateToAlbum: vi.fn(),
    navigateToArtist: vi.fn(),
    navigateToMix: vi.fn(),
  }),
}));

const api = vi.hoisted(() => ({
  getPlaylistDetails: vi.fn(),
  getPlaylistTracksPage: vi.fn(),
  getPlaylistRecommendations: vi.fn(),
  getPlaylistFolders: vi.fn(),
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

/** The playlist on the server, in its own order; edits change it. */
let server: Track[];
const graveyard = new Map<number, Track>();
/** Every entry the server ever listed, by entry id. */
const known = new Map<string, Track>();

/** Every response brings new objects, as the real one does. */
function serve(entries: Track[]) {
  server = entries;
  for (const t of entries) if (t.itemUuid) known.set(t.itemUuid, t);
  api.getPlaylistTracksPage.mockImplementation(
    (_id: string, offset: number, limit: number) =>
      Promise.resolve({
        items: server.slice(offset, offset + limit).map((t) => ({ ...t })),
        totalNumberOfItems: server.length,
        offset,
        limit,
      }),
  );
}

type Entry = { trackId: number; itemId: string; index?: number };
type Removed = { trackId: number; index: number };

/** Removals land on the server once `deleteGate` (if set) resolves. */
let deleteGate: Promise<void> | null;

function editOnServer() {
  vi.mocked(invoke).mockImplementation(async (cmd: string, args?: unknown) => {
    const a = args as Record<string, unknown>;
    if (cmd === "remove_playlist_entries") {
      if (deleteGate) await deleteGate;
      // As the backend: a position the caller gives is trusted (the server
      // ignores an entry id it no longer has); without one it looks the
      // entry up and skips one that is gone.
      const entries = (a.entries as Entry[]).map((e) => ({
        ...e,
        index: e.index ?? server.findIndex((t) => t.itemUuid === e.itemId),
      }));
      const found = entries.filter((e) => e.index >= 0);
      const removed = found.map((e) => {
        graveyard.set(e.trackId, known.get(e.itemId)!);
        return {
          trackId: e.trackId,
          itemType: "track",
          addedAt: "x",
          index: e.index,
        };
      });
      const gone = new Set(found.map((e) => e.itemId));
      server = server.filter((t) => !gone.has(t.itemUuid!));
      return { removed, skipped: entries.length - found.length, error: null };
    }
    if (cmd === "restore_playlist_entries") {
      const removed = [...(a.removed as Removed[])].sort(
        (x, y) => x.index - y.index,
      );
      for (const r of removed) {
        const next = [...server];
        next.splice(r.index, 0, graveyard.get(r.trackId)!);
        server = next;
      }
      return { restored: removed.length, error: null };
    }
    return undefined;
  });
}

const calls = (cmd: string) =>
  vi
    .mocked(invoke)
    .mock.calls.filter(([c]) => c === cmd)
    .map(([, a]) => a as Record<string, unknown>);

const pageOffsets = () =>
  api.getPlaylistTracksPage.mock.calls.map(([, offset]) => offset as number);

let scroller: HTMLElement;
let slot: HTMLElement;

function fakeViewport(el: HTMLElement, height: number) {
  Object.defineProperty(el, "clientHeight", { get: () => height });
  Object.defineProperty(el, "offsetHeight", { get: () => height });
  el.getBoundingClientRect = () =>
    ({ top: 0, left: 0, width: 800, height }) as DOMRect;
}

function renderPlaylist(store = signedIn(42)) {
  const tree = (shown: boolean) => (
    <Provider store={store}>
      <PageScrollProvider element={scroller} overlay={slot}>
        <ToastProvider>
          {shown ? (
            <PlaylistView playlistId="p" onBack={vi.fn()} />
          ) : (
            <div>Elsewhere</div>
          )}
        </ToastProvider>
      </PageScrollProvider>
    </Provider>
  );
  const utils = render(tree(true));
  return { ...utils, show: (shown: boolean) => utils.rerender(tree(shown)) };
}

/** Waits for the first page and for the page to know it's the user's own. */
async function ready(title: string) {
  await screen.findByText(title);
  await screen.findByRole("button", { name: "Edit playlist" });
}

const rowFor = (itemUuid: string) =>
  document.querySelector(`[data-row-key="${itemUuid}"]`) as HTMLElement;

const pick = (...itemUuids: string[]) =>
  itemUuids.forEach((k) => fireEvent.click(rowFor(k), { ctrlKey: true }));

async function removeSelected() {
  fireEvent.click(within(slot).getByRole("button", { name: "More actions" }));
  await act(async () => {
    fireEvent.click(await screen.findByRole("menuitem", { name: "Remove" }));
  });
}

const rowsTitled = (title: string) =>
  screen
    .queryAllByText(title)
    .map((el) => el.closest("[data-row-key]") as HTMLElement)
    .filter(Boolean);

const selectedCount = () =>
  slot.querySelector("[title$=' selected']")?.getAttribute("title");

const scrollToEnd = () =>
  act(() => intersections.forEach((cb) => cb([{ isIntersecting: true }])));

describe("PlaylistView selection", () => {
  beforeEach(() => {
    for (const m of Object.values(api)) m.mockReset();
    vi.mocked(invoke).mockReset();
    vi.mocked(invoke).mockImplementation(() => Promise.resolve(undefined));
    __resetPlaylistEditsForTests();
    graveyard.clear();
    known.clear();
    deleteGate = null;
    intersections = [];
    scroller = document.createElement("div");
    slot = document.createElement("div");
    scroller.appendChild(slot);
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
    api.getPlaylistFolders.mockResolvedValue({ items: [] });
    editOnServer();
  });

  afterEach(() => {
    cleanup();
    scroller.remove();
    vi.unstubAllGlobals();
    localStorage.clear();
  });

  it("removes only the selected copy of a duplicated song", async () => {
    serve([
      song(1, "Alpha"),
      song(7, "Dup Song", "first-copy"),
      song(2, "Beta"),
      song(7, "Dup Song", "second-copy"),
    ]);
    renderPlaylist();
    await ready("Beta");

    pick("second-copy");
    await removeSelected();

    expect(calls("remove_playlist_entries")).toEqual([
      {
        playlistId: "p",
        entries: [{ trackId: 7, itemId: "second-copy" }],
      },
    ]);
    await waitFor(() => expect(rowsTitled("Dup Song")).toHaveLength(1));
    expect(rowFor("first-copy")).not.toBeNull();
    expect(within(rowFor("first-copy")).getByText("2")).toBeTruthy();
    await screen.findByText("Removed 1 song from P");
    // Its own write: the rows already show it, so nothing reloads.
    expect(pageOffsets()).toEqual([0]);
  });

  it("undo after removing from a sorted view restores by original index", async () => {
    const store = signedIn(42);
    store.set(trackSortPrefsAtom, { p: { order: "NAME", direction: "ASC" } });
    // Custom order Gamma, Alpha, Beta; the page shows it sorted by title.
    const custom = [song(2, "Gamma"), song(1, "Alpha"), song(3, "Beta")];
    serve(custom);
    api.getPlaylistTracksPage.mockImplementation(
      (_id: string, offset: number, limit: number) => {
        const sorted = [...server].sort((a, b) =>
          a.title.localeCompare(b.title),
        );
        return Promise.resolve({
          items: sorted.slice(offset, offset + limit),
          totalNumberOfItems: sorted.length,
          offset,
          limit,
        });
      },
    );
    renderPlaylist(store);
    await ready("Beta");

    pick("entry-3");
    await removeSelected();

    expect(calls("remove_playlist_entries")).toEqual([
      {
        playlistId: "p",
        entries: [{ trackId: 3, itemId: "entry-3" }],
      },
    ]);
    await waitFor(() => expect(screen.queryByText("Beta")).toBeNull());

    await act(async () => {
      fireEvent.click(await screen.findByRole("button", { name: "Undo" }));
    });
    expect(calls("restore_playlist_entries")).toEqual([
      {
        playlistId: "p",
        removed: [{ trackId: 3, itemType: "track", addedAt: "x", index: 2 }],
      },
    ]);
    expect(server.map((t) => t.title)).toEqual(["Gamma", "Alpha", "Beta"]);
    await screen.findByText("Beta");
  });

  it("select all loads the rest of the playlist", async () => {
    serve(range(250).map((i) => song(i + 1, `Song ${i}`)));
    renderPlaylist();
    await ready("Song 0");

    fireEvent.keyDown(document.body, { key: "a", code: "KeyA", ctrlKey: true });
    expect(selectedCount()).toBe("100 selected");
    expect(
      screen.getByText("All 100 loaded songs are selected.", { exact: false }),
    ).toBeTruthy();

    await act(async () => {
      fireEvent.click(
        screen.getByRole("button", { name: "Select all 250 songs in P" }),
      );
    });

    await waitFor(() => expect(selectedCount()).toBe("250 selected"));
    expect(pageOffsets()).toEqual([0, 100, 200]);
    expect(
      screen.queryByText("All 100 loaded songs are selected.", {
        exact: false,
      }),
    ).toBeNull();
  });

  it("select all shows an error when the rest doesn't load", async () => {
    serve(range(150).map((i) => song(i + 1, `Song ${i}`)));
    renderPlaylist();
    await ready("Song 0");
    api.getPlaylistTracksPage.mockRejectedValue({
      status: 500,
      body: "nope",
    });

    fireEvent.keyDown(document.body, { key: "a", code: "KeyA", ctrlKey: true });
    await act(async () => {
      fireEvent.click(
        screen.getByRole("button", { name: "Select all 150 songs in P" }),
      );
    });

    await screen.findByText("Couldn't load the rest of P");
    expect(selectedCount()).toBe("100 selected");
  });

  it("sentences about a playlist without a title still read well", async () => {
    serve(range(150).map((i) => song(i + 1, `Song ${i}`)));
    api.getPlaylistDetails.mockResolvedValue({
      ...(await api.getPlaylistDetails()),
      title: "",
    });
    renderPlaylist();
    await ready("Song 0");

    fireEvent.keyDown(document.body, { key: "a", code: "KeyA", ctrlKey: true });
    expect(
      screen.getByRole("button", {
        name: "Select all 150 songs in the playlist",
      }),
    ).toBeTruthy();
  });

  it("bulk remove after load-more keeps the next page offset right", async () => {
    serve(range(300).map((i) => song(i + 1, `Song ${i}`)));
    renderPlaylist();
    await ready("Song 0");
    scrollToEnd();
    await waitFor(() => expect(pageOffsets()).toEqual([0, 100]));
    await act(() => new Promise((r) => setTimeout(r, 0)));

    pick("entry-6", "entry-7");
    await removeSelected();
    expect(calls("remove_playlist_entries")).toEqual([
      {
        playlistId: "p",
        entries: [
          { trackId: 6, itemId: "entry-6" },
          { trackId: 7, itemId: "entry-7" },
        ],
      },
    ]);
    await screen.findByText("Removed 2 songs from P");

    scrollToEnd();
    await waitFor(() => expect(pageOffsets()).toEqual([0, 100, 198]));

    // Nothing skipped or repeated at the page boundary.
    const input = screen.getByPlaceholderText(
      "Filter playlist on title, artist or album",
    );
    fireEvent.change(input, { target: { value: "Song 200" } });
    await waitFor(() => expect(rowsTitled("Song 200")).toHaveLength(1));
    fireEvent.change(input, { target: { value: "Song 199" } });
    await waitFor(() => expect(rowsTitled("Song 199")).toHaveLength(1));
  });

  it("an undo made after leaving the playlist and coming back shows up", async () => {
    serve([song(1, "Alpha"), song(2, "Beta"), song(3, "Gamma")]);
    const { show } = renderPlaylist();
    await ready("Beta");

    pick("entry-2");
    await removeSelected();
    const undo = await screen.findByRole("button", { name: "Undo" });

    show(false);
    show(true);
    await ready("Gamma");
    expect(screen.queryByText("Beta")).toBeNull();

    await act(async () => {
      fireEvent.click(undo);
    });
    await screen.findByText("Beta");
    expect(server.map((t) => t.title)).toEqual(["Alpha", "Beta", "Gamma"]);
  });

  it("reloads when another part of the app changes the playlist", async () => {
    serve([song(1, "Alpha"), song(2, "Beta")]);
    renderPlaylist();
    await ready("Beta");
    const { markPlaylistChanged } = await import("../lib/playlistEdits");

    server = [...server, song(3, "Gamma")];
    act(() => markPlaylistChanged("p"));

    await screen.findByText("Gamma");
    expect(screen.getByText("Alpha")).toBeTruthy();
  });

  it("a selection made before a reload still removes the right entries", async () => {
    serve([song(1, "Alpha"), song(2, "Beta"), song(3, "Gamma")]);
    renderPlaylist();
    await ready("Beta");
    const { markPlaylistChanged } = await import("../lib/playlistEdits");

    pick("entry-3");
    act(() => markPlaylistChanged("p"));
    await waitFor(() => expect(pageOffsets()).toEqual([0, 0]));
    await act(() => new Promise((r) => setTimeout(r, 0)));

    await removeSelected();
    expect(calls("remove_playlist_entries")).toEqual([
      {
        playlistId: "p",
        entries: [{ trackId: 3, itemId: "entry-3" }],
      },
    ]);
    await waitFor(() => expect(screen.queryByText("Gamma")).toBeNull());
  });

  it("scrolling on while a removal is on its way pages from after it lands", async () => {
    serve(range(250).map((i) => song(i + 1, `Song ${i}`)));
    renderPlaylist();
    await ready("Song 0");
    const gate = deferred();
    deleteGate = gate.promise;

    pick("entry-6", "entry-7");
    await removeSelected();
    scrollToEnd();
    await act(() => new Promise((r) => setTimeout(r, 0)));
    // The page waits: asked now, the server would still hold both songs.
    expect(pageOffsets()).toEqual([0]);

    await act(async () => gate.resolve());
    await waitFor(() => expect(pageOffsets()).toEqual([0, 98]));
    const input = screen.getByPlaceholderText(
      "Filter playlist on title, artist or album",
    );
    fireEvent.change(input, { target: { value: "Song 100" } });
    await waitFor(() => expect(rowsTitled("Song 100")).toHaveLength(1));
    fireEvent.change(input, { target: { value: "Song 99" } });
    await waitFor(() => expect(rowsTitled("Song 99")).toHaveLength(1));
  });

  it("the filter's fetch of the rest waits for a removal on its way", async () => {
    serve(range(150).map((i) => song(i + 1, `Song ${i}`)));
    renderPlaylist();
    await ready("Song 0");
    const gate = deferred();
    deleteGate = gate.promise;

    pick("entry-1");
    await removeSelected();
    const input = screen.getByPlaceholderText(
      "Filter playlist on title, artist or album",
    );
    fireEvent.focus(input);
    await act(() => new Promise((r) => setTimeout(r, 10)));
    expect(pageOffsets()).toEqual([0]);

    await act(async () => gate.resolve());
    await waitFor(() => expect(pageOffsets()).toEqual([0, 99]));
    fireEvent.change(input, { target: { value: "Song 100" } });
    await waitFor(() => expect(rowsTitled("Song 100")).toHaveLength(1));
  });

  it("scrolling on while the rows reload waits for them", async () => {
    serve(range(250).map((i) => song(i + 1, `Song ${i}`)));
    renderPlaylist();
    await ready("Song 0");
    const firstPage = deferred();
    const plain = api.getPlaylistTracksPage.getMockImplementation()!;
    api.getPlaylistTracksPage.mockImplementation(
      async (id: string, offset: number, limit: number) => {
        if (offset === 0) await firstPage.promise;
        return plain(id, offset, limit);
      },
    );
    const { markPlaylistChanged } = await import("../lib/playlistEdits");

    act(() => markPlaylistChanged("p"));
    await waitFor(() => expect(pageOffsets()).toEqual([0, 0]));
    scrollToEnd();
    await act(() => new Promise((r) => setTimeout(r, 0)));
    expect(pageOffsets()).toEqual([0, 0]);
    // The old rows stay up meanwhile.
    expect(screen.getByText("Song 0")).toBeTruthy();

    await act(async () => firstPage.resolve());
    await waitFor(() => expect(pageOffsets()).toEqual([0, 0, 100]));
    expect(rowsTitled("Song 0")).toHaveLength(1);
  });

  it("a removal made while the rows reload isn't brought back by them", async () => {
    serve([song(1, "Alpha"), song(2, "Beta"), song(3, "Gamma")]);
    renderPlaylist();
    await ready("Beta");
    const reloadPage = deferred();
    const plain = api.getPlaylistTracksPage.getMockImplementation()!;
    api.getPlaylistTracksPage.mockImplementationOnce(
      async (id: string, offset: number, limit: number) => {
        const page = await plain(id, offset, limit);
        await reloadPage.promise;
        return page;
      },
    );
    const { markPlaylistChanged } = await import("../lib/playlistEdits");

    act(() => markPlaylistChanged("p"));
    await waitFor(() => expect(pageOffsets()).toEqual([0, 0]));
    pick("entry-2");
    await removeSelected();
    await act(async () => reloadPage.resolve());

    await waitFor(() => expect(pageOffsets()).toEqual([0, 0, 0]));
    await act(() => new Promise((r) => setTimeout(r, 0)));
    expect(screen.queryByText("Beta")).toBeNull();
    expect(screen.getByText("Gamma")).toBeTruthy();
  });

  it("a reload after undo keeps as many rows as were loaded", async () => {
    serve(range(350).map((i) => song(i + 1, `Song ${i}`)));
    renderPlaylist();
    await ready("Song 0");
    scrollToEnd();
    await waitFor(() => expect(pageOffsets()).toEqual([0, 100]));
    await act(() => new Promise((r) => setTimeout(r, 0)));

    pick("entry-1");
    await removeSelected();
    await act(async () => {
      fireEvent.click(await screen.findByRole("button", { name: "Undo" }));
    });

    await waitFor(() =>
      expect(
        pageOffsets()
          .slice(2)
          .sort((a, b) => a - b),
      ).toEqual([0, 100]),
    );
    await screen.findByText("Song 0");
    // 200 rows back: the next page starts after them.
    scrollToEnd();
    await waitFor(() => expect(pageOffsets().slice(-1)).toEqual([200]));
  });

  it("a selected song removed through its own menu leaves the selection", async () => {
    serve(range(150).map((i) => song(i + 1, `Song ${i}`)));
    renderPlaylist();
    await ready("Song 2");
    pick("entry-2", "entry-3");
    expect(selectedCount()).toBe("2 selected");

    fireEvent.click(within(rowFor("entry-2")).getByTitle("More options"));
    await act(async () => {
      fireEvent.click(await screen.findByText("Remove from playlist"));
    });
    await waitFor(() => expect(screen.queryByText("Song 1")).toBeNull());
    expect(selectedCount()).toBe("1 selected");
  });

  it("a selected song deleted elsewhere leaves the selection when the rows reload", async () => {
    serve([song(1, "Alpha"), song(2, "Beta"), song(3, "Gamma")]);
    renderPlaylist();
    await ready("Beta");
    const { markPlaylistChanged } = await import("../lib/playlistEdits");
    pick("entry-2", "entry-3");

    server = server.filter((t) => t.itemUuid !== "entry-2");
    act(() => markPlaylistChanged("p"));
    await waitFor(() => expect(screen.queryByText("Beta")).toBeNull());
    expect(selectedCount()).toBe("1 selected");
  });

  it("a failed reload keeps the rows, says so, and the next change reloads them", async () => {
    serve([song(1, "Alpha"), song(2, "Beta"), song(3, "Gamma")]);
    renderPlaylist();
    await ready("Beta");
    const { markPlaylistChanged } = await import("../lib/playlistEdits");

    // Another device adds a song; the reload it brings fails.
    server = [...server, song(4, "Delta")];
    api.getPlaylistTracksPage.mockRejectedValueOnce({
      code: "Api",
      message: { status: 503, body: "offline" },
    });
    act(() => markPlaylistChanged("p"));
    await screen.findByText("Couldn't refresh the playlist");
    expect(screen.queryByText("Couldn't load playlist")).toBeNull();
    expect(screen.getByText("Alpha")).toBeTruthy();
    expect(screen.getByText("Gamma")).toBeTruthy();
    expect(screen.queryByText("Delta")).toBeNull();

    // The rows are stale: the next edit made here reloads them.
    pick("entry-1");
    await removeSelected();
    await screen.findByText("Delta");
    expect(screen.queryByText("Alpha")).toBeNull();
  });

  it("a song deleted elsewhere isn't counted as removed, and undo doesn't bring it back", async () => {
    serve([song(1, "Alpha"), song(2, "Beta"), song(3, "Gamma")]);
    renderPlaylist();
    await ready("Beta");

    // Deleted on another device; this page doesn't know yet.
    server = server.filter((t) => t.itemUuid !== "entry-2");
    pick("entry-2", "entry-3");
    await removeSelected();
    await screen.findByText("Removed 1 song from P; 1 was already gone");

    await act(async () => {
      fireEvent.click(await screen.findByRole("button", { name: "Undo" }));
    });
    await waitFor(() =>
      expect(server.map((t) => t.title)).toEqual(["Alpha", "Gamma"]),
    );
  });

  it("select all says when some songs can't be selected", async () => {
    serve(
      range(150).map((i) =>
        i === 120
          ? mkTrack(i + 1, { title: `Song ${i}`, streamReady: false })
          : song(i + 1, `Song ${i}`),
      ),
    );
    renderPlaylist();
    await ready("Song 0");

    fireEvent.keyDown(document.body, { key: "a", code: "KeyA", ctrlKey: true });
    await act(async () => {
      fireEvent.click(
        screen.getByRole("button", { name: "Select all 150 songs in P" }),
      );
    });

    await waitFor(() => expect(selectedCount()).toBe("149 selected"));
    await screen.findByText("Selected 149 of 150 songs; 1 isn't available");
  });
});
