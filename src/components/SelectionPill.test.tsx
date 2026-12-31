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
import {
  TrackSelectionProvider,
  type SelectionScopeOptions,
} from "../contexts/TrackSelectionContext";
import { manualQueueAtom } from "../atoms/playback";
import { rowDragActiveAtom } from "../atoms/ui";
import { favoriteTrackIdsAtom, favoriteVideoIdsAtom } from "../atoms/favorites";
import { __resetPlaylistEditsForTests } from "../lib/playlistEdits";
import { loadLanguage } from "../i18n";
import { LOCAL, localSong } from "../lib/localLibrary.fixture";
import type { Track } from "../types";
import { mkTrack, signedIn } from "./tv/tvTestUtils";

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

const addMenu = vi.hoisted(() => ({ trackIds: null as number[] | null }));
vi.mock("./AddToPlaylistMenu", () => ({
  default: (p: { trackIds: number[] }) => {
    addMenu.trackIds = p.trackIds;
    return <div data-testid="add-to-playlist-menu" />;
  },
}));

import TrackList from "./TrackList";
import { pillMode } from "./SelectionPill";

let pillWidth = 1000;
let zoom = 1;
const observers = new Set<StubResizeObserver>();
class StubResizeObserver {
  constructor(private cb: (entries: unknown[], obs: unknown) => void) {
    observers.add(this);
  }
  observe(el: HTMLElement) {
    // The hidden copy with every label: 4 px a letter plus 300 px around them.
    const width = () =>
      el.closest("[aria-hidden]")
        ? 300 + 4 * el.textContent!.length
        : pillWidth;
    el.getBoundingClientRect = () =>
      ({ top: 0, left: 0, width: width() * zoom, height: 0 }) as DOMRect;
    this.notify();
  }
  notify() {
    this.cb([], this);
  }
  disconnect() {
    observers.delete(this);
  }
  unobserve() {}
}
const resizeTo = (width: number) =>
  act(() => {
    pillWidth = width;
    observers.forEach((o) => o.notify());
  });

let slot: HTMLElement;
let scroller: HTMLElement;

type Invoke = (cmd: string, args?: Record<string, unknown>) => unknown;
function onInvoke(handlers: Record<string, Invoke>) {
  vi.mocked(invoke).mockImplementation(async (cmd: string, args?: unknown) => {
    const h = handlers[cmd];
    return h ? h(cmd, args as Record<string, unknown>) : undefined;
  });
}
const calls = (cmd: string) =>
  vi
    .mocked(invoke)
    .mock.calls.filter(([c]) => c === cmd)
    .map(([, a]) => a as Record<string, unknown>);

function setup(tracks: Track[], options: SelectionScopeOptions = {}) {
  const store = signedIn(42);
  const tree = (list: Track[], filtered = false) => (
    <Provider store={store}>
      <PageScrollProvider element={scroller} overlay={slot}>
        <ToastProvider>
          <TrackSelectionProvider scopeId="page" options={options}>
            <TrackList tracks={list} onPlay={vi.fn()} filtered={filtered} />
          </TrackSelectionProvider>
        </ToastProvider>
      </PageScrollProvider>
    </Provider>
  );
  const utils = render(tree(tracks));
  const row = (key: string) =>
    utils.container.querySelector(`[data-row-key="${key}"]`) as HTMLElement;
  const pick = (...keys: string[]) =>
    keys.forEach((k) => fireEvent.click(row(k), { ctrlKey: true }));
  const showList = (list: Track[], filtered = false) =>
    utils.rerender(tree(list, filtered));
  return { ...utils, store, row, pick, showList };
}

const pill = () => slot.querySelector("[data-selection-pill]");
const button = (name: string) => within(slot).getByRole("button", { name });
const noButton = (name: string) =>
  within(slot).queryByRole("button", { name }) === null;
const undo = () => screen.getByRole("button", { name: "Undo" });

beforeEach(() => {
  localStorage.clear();
  vi.mocked(invoke).mockReset();
  vi.mocked(invoke).mockImplementation(() => Promise.resolve(undefined));
  vi.stubGlobal("ResizeObserver", StubResizeObserver);
  addMenu.trackIds = null;
  pillWidth = 1000;
  zoom = 1;
  __resetPlaylistEditsForTests();
  scroller = document.createElement("div");
  slot = document.createElement("div");
  scroller.appendChild(slot);
  document.body.appendChild(scroller);
});

afterEach(async () => {
  cleanup();
  scroller.remove();
  observers.clear();
  document.documentElement.style.zoom = "";
  vi.unstubAllGlobals();
  await loadLanguage("en");
});

describe("pillMode", () => {
  it("shows labels only while the bar with all of them fits", () => {
    expect(pillMode(1200, 640)).toBe("full");
    expect(pillMode(640, 640)).toBe("full");
    expect(pillMode(639, 640)).toBe("icons");
    expect(pillMode(1200, 1201)).toBe("icons");
  });

  it("doesn't squeeze the labels by part of a pixel", () => {
    expect(pillMode(640.2, 640.4)).toBe("icons");
    expect(pillMode(641, 640.4)).toBe("full");
  });

  it("is compact below 480 px, whatever the labels need", () => {
    expect(pillMode(480, 640)).toBe("icons");
    expect(pillMode(479, 640)).toBe("compact");
    expect(pillMode(479, 300)).toBe("compact");
    expect(pillMode(0, 0)).toBe("compact");
  });
});

describe("SelectionPill labels", () => {
  const ownPlaylist = { playlistId: "p", isUserPlaylist: true };
  const labelled = () => pill()!.textContent!.includes("Add to playlist");
  /** The width at which the labels just fit, found by resizing. */
  const labelsNeed = () => {
    let width = 480;
    for (resizeTo(width); !pill()!.querySelector("button span"); )
      resizeTo(++width);
    return width;
  };

  it("follow the window's width in both directions", () => {
    const { pick } = setup([mkTrack(1)]);
    pick("entry-1");
    const fits = labelsNeed();
    for (const [width, shown] of [
      [fits, true],
      [fits - 1, false],
      [fits, true],
      [fits + 1, true],
      [fits - 1, false],
    ] as const) {
      resizeTo(width);
      expect(labelled()).toBe(shown);
    }
  });

  it("make room for the remove button, the count and the hint", () => {
    const tracks = Array.from({ length: 11 }, (_, i) => mkTrack(i + 1));
    const other = setup(tracks);
    other.pick("entry-1");
    const withoutRemove = labelsNeed();
    cleanup();

    const { pick, showList } = setup(tracks, ownPlaylist);
    pick("entry-1");
    const fits = labelsNeed();
    expect(fits).toBeGreaterThan(withoutRemove);
    pick(...tracks.slice(1, 10).map((t) => `entry-${t.id}`));
    expect(pill()!.textContent).toContain("10 selected");
    expect(labelled()).toBe(false);

    const forTen = labelsNeed();
    act(() => showList(tracks.slice(1), true));
    expect(pill()!.textContent).toContain("1 hidden by filter");
    expect(labelled()).toBe(false);
    act(() => showList(tracks, true));
    expect(pillWidth).toBe(forTen);
    expect(labelled()).toBe(true);
  });

  it("are measured again when the language changes", async () => {
    const { pick } = setup([mkTrack(1)]);
    pick("entry-1");
    labelsNeed();
    await act(async () => void (await loadLanguage("fr")));
    expect(button("Ajouter à une playlist").textContent).toBe("");
    labelsNeed();
    expect(button("Ajouter à une playlist").textContent).toBe(
      "Ajouter à une playlist",
    );
    await act(async () => void (await loadLanguage("en")));
    expect(labelled()).toBe(true);
  });

  it("don't depend on the page zoom by itself", () => {
    const { pick } = setup([mkTrack(1)]);
    pick("entry-1");
    const fits = labelsNeed();
    zoom = 1.5;
    document.documentElement.style.zoom = "1.5";
    resizeTo(fits);
    expect(labelled()).toBe(true);
    resizeTo(fits - 1);
    expect(labelled()).toBe(false);
    resizeTo(480);
    expect(noButton("Add to queue")).toBe(false);
    resizeTo(479);
    expect(noButton("Add to queue")).toBe(true);
  });

  it("are shorter than in menus where a language needs it", async () => {
    await loadLanguage("es");
    pillWidth = 479;
    const { pick } = setup([mkTrack(1)]);
    pick("entry-1");
    fireEvent.click(button("Más acciones"));
    expect(
      screen.getByRole("menuitem", { name: "Agregar a la fila" }),
    ).toBeTruthy();
    resizeTo(1000);
    expect(button("A la fila")).toBeTruthy();
    expect(button("A continuación")).toBeTruthy();
  });

  it("are read out once", () => {
    const { pick } = setup([mkTrack(1)], ownPlaylist);
    pick("entry-1");
    expect(within(slot).getAllByRole("button")).toHaveLength(6);
    const hidden = slot.querySelectorAll("[aria-hidden] button");
    expect(hidden).toHaveLength(0);
  });
});

describe("SelectionPill", () => {
  it("renders into the page's overlay slot only while something is selected", () => {
    const { pick } = setup([mkTrack(1), mkTrack(2)]);
    expect(pill()).toBeNull();
    pick("entry-2");
    expect(pill()).not.toBeNull();
    expect(pill()!.textContent).toContain("1 selected");
    fireEvent.click(button("Clear selection"));
    expect(pill()).toBeNull();
  });

  it("play next keeps list order", () => {
    const { store, pick } = setup([mkTrack(1), mkTrack(2), mkTrack(3)]);
    store.set(manualQueueAtom, [mkTrack(9)]);
    pick("entry-3", "entry-1", "entry-2");
    fireEvent.click(button("Play next"));
    expect(store.get(manualQueueAtom).map((t) => t.id)).toEqual([1, 2, 3, 9]);
  });

  it("add to queue appends in list order and keeps both copies of a song", () => {
    const tracks = [
      mkTrack(1),
      mkTrack(7, { itemUuid: "e-a" }),
      mkTrack(7, { itemUuid: "e-b" }),
    ];
    const { store, pick } = setup(tracks);
    pick("e-b", "entry-1", "e-a");
    fireEvent.click(button("Add to queue"));
    expect(store.get(manualQueueAtom).map((t) => t.id)).toEqual([1, 7, 7]);
  });

  it("love unloves when all are loved", async () => {
    const tracks = [mkTrack(1), mkTrack(5, { itemType: "video" })];
    const { store, pick } = setup(tracks);
    store.set(favoriteTrackIdsAtom, new Set([1]));
    store.set(favoriteVideoIdsAtom, new Set([5]));
    pick("entry-1", "entry-5");
    fireEvent.click(button("Unlove"));
    await screen.findByText("Removed 2 songs from Loved Tracks");
    expect(calls("remove_favorite_track")).toEqual([
      { userId: 42, trackId: 1 },
    ]);
    expect(calls("remove_favorite_video")).toEqual([
      { userId: 42, videoId: 5 },
    ]);
    expect(calls("add_favorite_track")).toEqual([]);
  });

  it("keeps the focus on the love button when it turns into unlove", async () => {
    const { pick } = setup([mkTrack(1)]);
    pick("entry-1");
    const love = button("Love");
    love.focus();
    fireEvent.click(love);
    await screen.findByText("Loved 1 song");
    expect(button("Unlove")).toBe(love);
    expect(document.activeElement).toBe(love);
  });

  it("love adds only the unloved songs", async () => {
    const { store, pick } = setup([mkTrack(1), mkTrack(2)]);
    store.set(favoriteTrackIdsAtom, new Set([1]));
    pick("entry-1", "entry-2");
    fireEvent.click(button("Love"));
    await screen.findByText("Loved 1 song");
    expect(calls("add_favorite_track")).toEqual([{ userId: 42, trackId: 2 }]);
    expect(calls("remove_favorite_track")).toEqual([]);
    // The pill is still up, so the toast is lifted above it.
    expect(pill()).not.toBeNull();
    expect(document.querySelector(".sone-toasts")!.className).toContain(
      "bottom-[164px]",
    );
  });

  it("remove shows undo and undo restores", async () => {
    const removed = [
      { trackId: 1, itemType: "track", addedAt: "a1", index: 0 },
      { trackId: 3, itemType: "track", addedAt: "a3", index: 2 },
    ];
    onInvoke({
      remove_playlist_entries: () => ({ removed, skipped: 0, error: null }),
      restore_playlist_entries: () => ({ restored: 2, error: null }),
    });
    const onRemoved = vi.fn();
    const onRestored = vi.fn();
    const tracks = [
      mkTrack(1, { dateAdded: "a1", itemType: "track" }),
      mkTrack(2),
      mkTrack(3, { dateAdded: "a3", itemType: "track" }),
    ];
    const { pick } = setup(tracks, {
      playlistId: "p",
      playlistName: "Road trip",
      isUserPlaylist: true,
      onRemoved,
      onRestored,
    });
    pick("entry-3", "entry-1");
    fireEvent.click(button("Remove"));

    expect(onRemoved).toHaveBeenCalledWith([tracks[0], tracks[2]]);
    expect(pill()).toBeNull();
    await screen.findByText("Removed 2 songs from Road trip");
    expect(calls("remove_playlist_entries")).toEqual([
      {
        playlistId: "p",
        entries: [
          {
            trackId: 1,
            itemId: "entry-1",
            itemType: "track",
            addedAt: "a1",
          },
          {
            trackId: 3,
            itemId: "entry-3",
            itemType: "track",
            addedAt: "a3",
          },
        ],
      },
    ]);
    expect(onRestored).not.toHaveBeenCalled();

    fireEvent.click(undo());
    await waitFor(() => expect(onRestored).toHaveBeenCalledTimes(1));
    expect(calls("restore_playlist_entries")).toEqual([
      { playlistId: "p", removed },
    ]);
  });

  it("remove counts what landed and names what was already gone", async () => {
    onInvoke({
      remove_playlist_entries: () => ({
        removed: [
          { trackId: 1, itemType: "track", addedAt: null, index: 0 },
          { trackId: 2, itemType: "track", addedAt: null, index: 1 },
        ],
        skipped: 1,
        error: null,
      }),
    });
    const { pick } = setup([mkTrack(1), mkTrack(2), mkTrack(3)], {
      playlistId: "p",
      playlistName: "Road trip",
      isUserPlaylist: true,
      onRemoved: vi.fn(),
    });
    pick("entry-1", "entry-2", "entry-3");
    fireEvent.click(button("Remove"));
    await screen.findByText(
      "Removed 2 songs from Road trip; 1 was already gone",
    );
    expect(undo()).toBeTruthy();
  });

  it("remove speaks of the playlist when its name isn't known", async () => {
    onInvoke({
      remove_playlist_entries: () => ({
        removed: [{ trackId: 1, itemType: "track", addedAt: null, index: 0 }],
        skipped: 2,
        error: null,
      }),
    });
    const { pick } = setup([mkTrack(1), mkTrack(2), mkTrack(3)], {
      playlistId: "p",
      isUserPlaylist: true,
    });
    pick("entry-1", "entry-2", "entry-3");
    fireEvent.click(button("Remove"));
    await screen.findByText(
      "Removed 1 song from the playlist; 2 were already gone",
    );
  });

  it("selecting in a second list on the page clears the first: one pill", () => {
    const store = signedIn(42);
    const first = [mkTrack(1), mkTrack(2)];
    const second = [mkTrack(3), mkTrack(4)];
    const { container } = render(
      <Provider store={store}>
        <PageScrollProvider element={scroller} overlay={slot}>
          <ToastProvider>
            <TrackList tracks={first} onPlay={vi.fn()} />
            <TrackList tracks={second} onPlay={vi.fn()} />
          </ToastProvider>
        </PageScrollProvider>
      </Provider>,
    );
    const row = (key: string) =>
      container.querySelector(`[data-row-key="${key}"]`) as HTMLElement;
    fireEvent.click(row("entry-1"), { ctrlKey: true });
    fireEvent.click(row("entry-3"), { ctrlKey: true });
    expect(slot.querySelectorAll("[data-selection-pill]")).toHaveLength(1);
    expect(row("entry-1").getAttribute("data-selected")).toBeNull();
    expect(row("entry-3").getAttribute("data-selected")).toBe("true");
    fireEvent.click(row("entry-2"), { ctrlKey: true });
    expect(slot.querySelectorAll("[data-selection-pill]")).toHaveLength(1);
    expect(row("entry-3").getAttribute("data-selected")).toBeNull();
  });

  it("remove failure reloads and shows an error", async () => {
    onInvoke({
      remove_playlist_entries: () => ({
        removed: [],
        skipped: 0,
        error: { kind: "Api", message: { status: 500, body: "boom" } },
      }),
    });
    const onRemoved = vi.fn();
    const onRestored = vi.fn();
    const { pick } = setup([mkTrack(1), mkTrack(2)], {
      playlistId: "p",
      playlistName: "Road trip",
      isUserPlaylist: true,
      onRemoved,
      onRestored,
    });
    pick("entry-1", "entry-2");
    fireEvent.click(button("Remove"));
    await screen.findByText("Couldn't remove 2 songs from Road trip");
    expect(onRemoved).toHaveBeenCalledTimes(1);
    expect(onRestored).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole("button", { name: "Undo" })).toBeNull();
  });

  it("remove sends a pending move first", async () => {
    onInvoke({
      remove_playlist_entries: () => ({ removed: [], skipped: 0, error: null }),
    });
    let flushed!: () => void;
    const flush = vi.fn(
      () => new Promise<void>((resolve) => (flushed = resolve)),
    );
    const onRemoved = vi.fn();
    const { pick } = setup([mkTrack(1), mkTrack(2)], {
      playlistId: "p",
      playlistName: "Road trip",
      isUserPlaylist: true,
      onRemoved,
      reorder: { flush } as unknown as SelectionScopeOptions["reorder"],
    });
    pick("entry-1");
    fireEvent.click(button("Remove"));

    expect(flush).toHaveBeenCalledTimes(1);
    await act(async () => {});
    expect(onRemoved).not.toHaveBeenCalled();
    expect(calls("remove_playlist_entries")).toEqual([]);

    await act(async () => flushed());
    await waitFor(() =>
      expect(calls("remove_playlist_entries")).toHaveLength(1),
    );
    expect(onRemoved).toHaveBeenCalledTimes(1);
  });

  it("a selection made while remove waits for a pending move is kept", async () => {
    onInvoke({
      remove_playlist_entries: () => ({ removed: [], skipped: 0, error: null }),
    });
    let flushed!: () => void;
    const flush = vi.fn(
      () => new Promise<void>((resolve) => (flushed = resolve)),
    );
    const { pick, container } = setup([mkTrack(1), mkTrack(2)], {
      playlistId: "p",
      playlistName: "Road trip",
      isUserPlaylist: true,
      onRemoved: vi.fn(),
      reorder: { flush } as unknown as SelectionScopeOptions["reorder"],
    });
    pick("entry-1");
    fireEvent.click(button("Remove"));
    await act(async () => {});
    pick("entry-2");

    await act(async () => flushed());
    await waitFor(() =>
      expect(calls("remove_playlist_entries")).toHaveLength(1),
    );
    const selected = Array.from(
      container.querySelectorAll("[data-selected='true']"),
    ).map((r) => r.getAttribute("data-row-key"));
    expect(selected).toEqual(["entry-2"]);
    expect(pill()).not.toBeNull();
  });

  it("remove failure from a rejected call reloads and shows an error", async () => {
    onInvoke({
      remove_playlist_entries: () => {
        throw { kind: "Network", message: "offline" };
      },
    });
    const onRestored = vi.fn();
    const { pick } = setup([mkTrack(1)], {
      playlistId: "p",
      playlistName: "Road trip",
      isUserPlaylist: true,
      onRemoved: vi.fn(),
      onRestored,
    });
    pick("entry-1");
    fireEvent.click(button("Remove"));
    await screen.findByText("Couldn't remove 1 song from Road trip");
    expect(onRestored).toHaveBeenCalledTimes(1);
  });

  it("partial remove offers undo only for what landed", async () => {
    const landed = [{ trackId: 1, itemType: "track", addedAt: null, index: 0 }];
    onInvoke({
      remove_playlist_entries: () => ({
        removed: landed,
        skipped: 0,
        error: { kind: "Api", message: { status: 429, body: "slow down" } },
      }),
      restore_playlist_entries: () => ({ restored: 1, error: null }),
    });
    const onRestored = vi.fn();
    const { pick } = setup([mkTrack(1), mkTrack(2), mkTrack(3)], {
      playlistId: "p",
      playlistName: "Road trip",
      isUserPlaylist: true,
      onRemoved: vi.fn(),
      onRestored,
    });
    pick("entry-1", "entry-2", "entry-3");
    fireEvent.click(button("Remove"));
    await screen.findByText("Removed 1 of 3 songs — something went wrong");
    expect(onRestored).toHaveBeenCalledTimes(1);

    fireEvent.click(undo());
    await waitFor(() => expect(onRestored).toHaveBeenCalledTimes(2));
    expect(calls("restore_playlist_entries")).toEqual([
      { playlistId: "p", removed: landed },
    ]);
  });

  it("add to playlist sends a duplicated song once", () => {
    const tracks = [
      mkTrack(7, { itemUuid: "e-a" }),
      mkTrack(8),
      mkTrack(7, { itemUuid: "e-b" }),
    ];
    const { pick } = setup(tracks);
    pick("e-a", "entry-8", "e-b");
    fireEvent.click(button("Add to playlist"));
    expect(screen.getByTestId("add-to-playlist-menu")).toBeTruthy();
    expect(addMenu.trackIds).toEqual([7, 8]);
  });

  it("pill shows hidden-by-filter count", () => {
    const tracks = [mkTrack(1), mkTrack(2), mkTrack(3)];
    const { pick, showList } = setup(tracks);
    pick("entry-1", "entry-2");
    expect(pill()!.textContent).toContain("2 selected");
    expect(pill()!.textContent).not.toContain("hidden by filter");
    act(() => showList([tracks[0], tracks[2]], true));
    expect(pill()!.textContent).toContain("2 selected · 1 hidden by filter");
    act(() => showList(tracks, true));
    expect(pill()!.textContent).not.toContain("hidden by filter");
  });

  it("pill says selected songs aren't shown, not filtered, when no filter is on", () => {
    const tracks = [mkTrack(1), mkTrack(2), mkTrack(3)];
    const { pick, showList } = setup(tracks);
    pick("entry-1", "entry-2");
    act(() => showList([tracks[0], tracks[2]]));
    expect(pill()!.textContent).toContain("2 selected · 1 not shown");
    expect(pill()!.textContent).not.toContain("filter");
  });

  it("remove is absent outside your own playlists", () => {
    const { pick } = setup([mkTrack(1)], {
      playlistId: "p",
      isUserPlaylist: false,
    });
    pick("entry-1");
    expect(noButton("Remove")).toBe(true);
    cleanup();

    pillWidth = 300;
    const second = setup([mkTrack(1)], { isUserPlaylist: true });
    second.pick("entry-1");
    fireEvent.click(button("More actions"));
    expect(screen.getByRole("menuitem", { name: "Add to queue" })).toBeTruthy();
    expect(screen.queryByRole("menuitem", { name: "Remove" })).toBeNull();
  });

  it("hides while rows are being dragged", () => {
    const { pick, store } = setup([mkTrack(1), mkTrack(2)]);
    pick("entry-2");
    expect(pill()).not.toBeNull();
    act(() => store.set(rowDragActiveAtom, true));
    expect(pill()).toBeNull();
    act(() => store.set(rowDragActiveAtom, false));
    expect(pill()).not.toBeNull();
  });

  it("icons mode keeps tooltips and compact moves queue and remove under more", () => {
    pillWidth = 500;
    const first = setup([mkTrack(1)], {
      playlistId: "p",
      isUserPlaylist: true,
    });
    first.pick("entry-1");
    expect(button("Add to queue").getAttribute("title")).toBe("Add to queue");
    expect(button("Add to queue").textContent).toBe("");
    cleanup();

    pillWidth = 400;
    const second = setup([mkTrack(1)], {
      playlistId: "p",
      isUserPlaylist: true,
    });
    second.pick("entry-1");
    expect(noButton("Add to queue")).toBe(true);
    expect(noButton("Remove")).toBe(true);
    expect(button("Play next")).toBeTruthy();
    expect(button("Add to playlist")).toBeTruthy();
    expect(button("Love")).toBeTruthy();
    fireEvent.click(button("More actions"));
    expect(screen.getByRole("menuitem", { name: "Add to queue" })).toBeTruthy();
    expect(screen.getByRole("menuitem", { name: "Remove" })).toBeTruthy();
  });

  it.each([1000, 600, 400])(
    "local songs can only be queued, at a width of %d",
    (width) => {
      pillWidth = width;
      const { store, pick } = setup([localSong(1), localSong(2)]);
      pick(`t${LOCAL + 1}`, `t${LOCAL + 2}`);
      const names = within(slot)
        .getAllByRole("button")
        .map((b) => b.getAttribute("aria-label"));
      expect(names).toEqual(["Play next", "Add to queue", "Clear selection"]);
      fireEvent.click(button("Add to queue"));
      expect(store.get(manualQueueAtom).map((t) => t.id)).toEqual([
        LOCAL + 1,
        LOCAL + 2,
      ]);
    },
  );

  describe("move", () => {
    const fakeReorder = (enabled = true) => ({
      enabled,
      blockedReason: enabled ? null : "Only in playlist order",
      sortLabel: null,
      moveBefore: vi.fn(() => Promise.resolve()),
      moveToTop: vi.fn(() => Promise.resolve()),
      moveToBottom: vi.fn(() => Promise.resolve()),
      nudge: vi.fn(),
      flush: vi.fn(() => Promise.resolve()),
    });
    const own = (reorder: ReturnType<typeof fakeReorder>) => ({
      playlistId: "p",
      isUserPlaylist: true,
      reorder,
    });
    const toolbarLabels = () =>
      within(pill() as HTMLElement)
        .getAllByRole("button")
        .map((b) => b.getAttribute("aria-label"));

    it("sits between love and remove and moves the selection to the top or bottom", () => {
      const reorder = fakeReorder();
      const tracks = [mkTrack(1), mkTrack(2), mkTrack(3)];
      const { pick } = setup(tracks, own(reorder));
      pick("entry-3", "entry-1");
      const labels = toolbarLabels();
      expect(labels.indexOf("Move")).toBe(labels.indexOf("Love") + 1);
      expect(labels.indexOf("Remove")).toBe(labels.indexOf("Move") + 1);

      fireEvent.click(button("Move"));
      const menu = screen.getByRole("menu");
      expect(
        within(menu)
          .getAllByRole("menuitem")
          .map((i) => i.textContent),
      ).toEqual(["Move to top", "Move to bottom"]);
      expect(menu.textContent).toContain("Alt+↑ / Alt+↓ moves one step");
      fireEvent.click(screen.getByRole("menuitem", { name: "Move to top" }));
      expect(reorder.moveToTop).toHaveBeenCalledWith([tracks[0], tracks[2]]);
      expect(screen.queryByRole("menu")).toBeNull();
      expect(pill()!.textContent).toContain("2 selected");

      fireEvent.click(button("Move"));
      fireEvent.click(screen.getByRole("menuitem", { name: "Move to bottom" }));
      expect(reorder.moveToBottom).toHaveBeenCalledWith([tracks[0], tracks[2]]);
    });

    it("is disabled outside playlist order", () => {
      const reorder = fakeReorder(false);
      const { pick } = setup([mkTrack(1)], own(reorder));
      pick("entry-1");
      const move = button("Move") as HTMLButtonElement;
      expect(move.disabled).toBe(true);
      expect(move.title).toBe("Only in playlist order");
      fireEvent.click(move);
      expect(screen.queryByRole("menu")).toBeNull();
    });

    it("is absent without reorder", () => {
      const { pick } = setup([mkTrack(1)], {
        playlistId: "p",
        isUserPlaylist: true,
      });
      pick("entry-1");
      expect(noButton("Move")).toBe(true);
    });

    it("compact mode puts move under more", () => {
      pillWidth = 400;
      const reorder = fakeReorder();
      const { pick } = setup([mkTrack(1), mkTrack(2)], own(reorder));
      pick("entry-2");
      expect(noButton("Move")).toBe(true);
      fireEvent.click(button("More actions"));
      const menu = screen.getByRole("menu");
      expect(
        within(menu)
          .getAllByRole("menuitem")
          .map((i) => i.textContent),
      ).toEqual(["Add to queue", "Move to top", "Move to bottom", "Remove"]);
      expect(menu.textContent).toContain("Alt+↑ / Alt+↓ moves one step");
      fireEvent.click(screen.getByRole("menuitem", { name: "Move to bottom" }));
      expect(reorder.moveToBottom).toHaveBeenCalledWith([
        expect.objectContaining({ id: 2 }),
      ]);
    });

    it("an open move menu closes for good when the pill gets compact", () => {
      const { pick } = setup([mkTrack(1), mkTrack(2)], own(fakeReorder()));
      pick("entry-2");
      fireEvent.click(button("Move"));
      expect(screen.queryByRole("menu")).not.toBeNull();
      resizeTo(400);
      expect(screen.queryByRole("menu")).toBeNull();
      resizeTo(1000);
      expect(button("Move")).toBeTruthy();
      expect(screen.queryByRole("menu")).toBeNull();
    });

    it("compact mode disables the move items outside playlist order", () => {
      pillWidth = 400;
      const reorder = fakeReorder(false);
      const { pick } = setup([mkTrack(1)], own(reorder));
      pick("entry-1");
      fireEvent.click(button("More actions"));
      const top = screen.getByRole("menuitem", {
        name: "Move to top",
      }) as HTMLButtonElement;
      expect(top.disabled).toBe(true);
      expect(top.title).toBe("Only in playlist order");
    });
  });
});
