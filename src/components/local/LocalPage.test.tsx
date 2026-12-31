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
import { loadLanguage } from "../../i18n";
import {
  localLibraryAtom,
  localLoadFailedAtom,
  localScanProgressAtom,
  localSortAtom,
} from "../../atoms/local";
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
  localFolder,
  localLibrary,
  localSong,
} from "../../lib/localLibrary.fixture";
import type { LocalLibrary, Track } from "../../types";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
const nav = vi.hoisted(() => ({
  navigateToAlbum: vi.fn(),
  navigateToLocalAlbum: vi.fn(),
  navigateToArtist: vi.fn(),
}));
vi.mock("../../hooks/useNavigation", () => ({ useNavigation: () => nav }));
const cardRendered = vi.hoisted(() => vi.fn());
vi.mock("../MediaCard", async (original) => {
  const { default: MediaCard } =
    await original<typeof import("../MediaCard")>();
  return {
    default: (props: Parameters<typeof MediaCard>[0]) => {
      cardRendered(props.item.title);
      return <MediaCard {...props} />;
    },
  };
});

import LocalPage from "./LocalPage";

class StubResizeObserver {
  constructor(private cb: (entries: unknown[], obs: unknown) => void) {}
  observe() {
    this.cb(
      [
        {
          borderBoxSize: [{ inlineSize: 800, blockSize: 480 }],
          contentRect: { width: 800 },
        },
      ],
      this,
    );
  }
  disconnect() {}
  unobserve() {}
}

let reachEnd: () => void;
class StubIntersectionObserver {
  constructor(cb: (entries: { isIntersecting: boolean }[]) => void) {
    reachEnd = () => cb([{ isIntersecting: true }]);
  }
  observe() {}
  disconnect() {}
}

let scroller: HTMLElement;
let slot: HTMLElement;

const album = (n: number, title: string) => ({ id: ALBUM_ID + n, title });
const by = (name: string) => ({ artist: { id: 0, name } });
/** Shown by artist as: Ann's Zebra, Bob's Apple, Cat's Mango. */
const threeSongs = [
  localSong(3, { title: "Mango", ...by("Cat"), album: album(1, "Fruit") }),
  localSong(1, { title: "Zebra", ...by("Ann"), album: album(2, "Animals") }),
  localSong(2, { title: "Apple", ...by("Bob"), album: album(1, "Fruit") }),
];
const twoAlbums = [
  localAlbum({ id: ALBUM_ID + 2, title: "Animals", artist: "Ann" }),
  localAlbum({ id: ALBUM_ID + 1, title: "Fruit", artist: "Various artists" }),
];
const three = (over: Partial<LocalLibrary> = {}) =>
  localLibrary({ songs: threeSongs, albums: twoAlbums, ...over });

function setup(library: LocalLibrary | null, store = createStore()) {
  store.set(localLibraryAtom, library);
  const view = render(
    <Provider store={store}>
      <PageScrollProvider element={scroller} overlay={slot}>
        <ToastProvider>
          <LocalPage />
        </ToastProvider>
      </PageScrollProvider>
    </Provider>,
  );
  const rows = () =>
    [...view.container.querySelectorAll("[data-row-key]")].map((r) =>
      r.querySelector(".font-medium")!.textContent!.trim(),
    );
  const row = (title: string) =>
    screen.getByText(title).closest("[data-row-key]") as HTMLElement;
  return { ...view, store, rows, row };
}

const button = (name: string) => screen.getByRole("button", { name });
const noButton = (name: string) => screen.queryByRole("button", { name });
const click = (el: HTMLElement) =>
  act(async () => {
    fireEvent.click(el);
  });
const header = (name: string) =>
  screen.getByText(name, { selector: "span.cursor-pointer.select-none" });
const count = (cmd: string) =>
  invoke.mock.calls.filter(([c]) => c === cmd).length;

function filter(text: string) {
  vi.useFakeTimers();
  fireEvent.change(screen.getByRole("textbox"), { target: { value: text } });
  act(() => void vi.advanceTimersByTime(300));
  vi.useRealTimers();
}

beforeEach(() => {
  localStorage.clear();
  window.history.replaceState(null, "");
  invoke.mockReset();
  invoke.mockImplementation(() => Promise.resolve({}));
  for (const fn of Object.values(nav)) fn.mockReset();
  vi.stubGlobal("ResizeObserver", StubResizeObserver);
  vi.stubGlobal("IntersectionObserver", StubIntersectionObserver);
  scroller = document.createElement("div");
  slot = scroller.appendChild(document.createElement("div"));
  document.body.appendChild(scroller);
  for (const height of ["clientHeight", "offsetHeight"]) {
    Object.defineProperty(scroller, height, { get: () => 480 });
  }
});
afterEach(() => {
  cleanup();
  scroller.remove();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("before there are songs", () => {
  it("explains itself without folders and offers only Add folder", async () => {
    setup(localLibrary({ folders: [], songs: [], albums: [] }));
    expect(screen.getByText("Play the music on this computer")).toBeTruthy();
    expect(screen.getAllByRole("button")).toEqual([button("Add folder")]);
    expect(screen.queryByText("Title")).toBeNull();
    await click(button("Add folder"));
    expect(count("pick_local_folder")).toBe(1);
  });

  it("shows how far the first scan is", () => {
    const { store } = setup(
      localLibrary({ songs: [], albums: [], lastScan: null, scanning: true }),
    );
    expect(screen.getByText("Looking for songs…")).toBeTruthy();
    act(() => store.set(localScanProgressAtom, { read: 120, found: 800 }));
    expect(screen.getByText("Reading 120 of 800")).toBeTruthy();
    expect(screen.queryByText("No songs found")).toBeNull();
    expect(noButton("Songs")).toBeNull();
    expect(noButton("Play")).toBeNull();
  });

  it("doesn't look for songs for ever when no scan reports", async () => {
    vi.useFakeTimers();
    const never = { songs: [], albums: [], lastScan: null };
    const { store } = setup(localLibrary({ ...never, scanning: false }));
    // A folder that was just added: its scan reports in a moment.
    expect(screen.getByText("Looking for songs…")).toBeTruthy();
    expect(screen.queryByText("Not scanned yet")).toBeNull();

    act(() => void vi.advanceTimersByTime(3000));
    expect(screen.getByText("Not scanned yet")).toBeTruthy();
    expect(screen.queryByText("Looking for songs…")).toBeNull();
    act(() => store.set(localScanProgressAtom, { read: 0, found: 0 }));
    expect(screen.getByText("Looking for songs…")).toBeTruthy();
    expect(screen.queryByText("Not scanned yet")).toBeNull();
    act(() => store.set(localScanProgressAtom, null));
    act(() => void vi.advanceTimersByTime(3000));
    await click(button("Rescan"));
    expect(count("scan_local_library")).toBe(1);

    act(() =>
      store.set(localLibraryAtom, localLibrary({ ...never, scanning: true })),
    );
    act(() => void vi.advanceTimersByTime(60_000));
    expect(screen.getByText("Looking for songs…")).toBeTruthy();
    expect(screen.queryByText("Not scanned yet")).toBeNull();
  });

  it("says when no folder is connected and offers Folders", async () => {
    setup(
      localLibrary({
        folders: [localFolder({ connected: false })],
        songs: [],
        albums: [],
      }),
    );
    expect(screen.getByText("Not connected")).toBeTruthy();
    expect(noButton("Songs")).toBeNull();
    await click(button("Folders"));
    expect(screen.getByRole("dialog", { name: "Local folders" })).toBeTruthy();
  });

  it("says when the folders have no songs", () => {
    setup(localLibrary({ songs: [], albums: [] }));
    expect(screen.getByText("No songs found")).toBeTruthy();
  });

  it("offers another try after a failed load", async () => {
    const store = createStore();
    store.set(localLoadFailedAtom, true);
    setup(null, store);
    expect(screen.getByText("Couldn't load your local music")).toBeTruthy();
    await click(button("Try again"));
    expect(store.get(localLoadFailedAtom)).toBe(false);
    expect(noButton("Try again")).toBeNull();
  });
});

describe("header", () => {
  it("counts songs and folders and says when it scanned", () => {
    const lastScan = Math.floor(new Date().setHours(14, 2, 0, 0) / 1000);
    setup(three({ lastScan }));
    expect(
      screen.getByText(/^3 songs · 1 folder · Scanned today at .*02/),
    ).toBeTruthy();
  });

  it("shows a later scan's progress while the songs stay", () => {
    const { store, rows } = setup(three());
    act(() => store.set(localScanProgressAtom, { read: 1200, found: 20000 }));
    expect(
      screen.getByText("3 songs · 1 folder · Reading 1,200 of 20,000"),
    ).toBeTruthy();
    expect(rows()).toHaveLength(3);
    expect((button("Rescan") as HTMLButtonElement).disabled).toBe(true);
  });

  it("Rescan starts a scan, and says so when that fails", async () => {
    setup(three());
    await click(button("Rescan"));
    expect(count("scan_local_library")).toBe(1);
    invoke.mockRejectedValue("no");
    await click(button("Rescan"));
    expect(screen.getByText("Couldn't start the scan")).toBeTruthy();
  });
});

describe("songs", () => {
  it("has the tabs Songs and Albums, and nothing for online songs", () => {
    const { container } = setup(three());
    expect(button("Songs")).toBeTruthy();
    expect(button("Albums")).toBeTruthy();
    expect(noButton("Playlists")).toBeNull();
    expect(screen.getAllByText("FLAC 24/96")).toHaveLength(3);
    expect(container.querySelector('[title*="favorites"]')).toBeNull();
    expect(container.querySelector('[title="Add to playlist"]')).toBeNull();
  });

  it("never lists a song that can't be played", () => {
    const gone = localSong(9, { title: "Gone", streamReady: false });
    const { rows } = setup(three({ songs: [...threeSongs, gone] }));
    expect(rows()).toEqual(["Zebra", "Apple", "Mango"]);
    expect(screen.getByText(/^3 songs/)).toBeTruthy();
  });

  it("sorts by its headers and returns to the artist on the third click", async () => {
    const { rows } = setup(three());
    const arrows = (name: string) =>
      header(name).querySelector("svg")?.getAttribute("class") ?? "";
    expect(arrows("Artist")).toContain("chevron-up");

    await click(header("Title"));
    expect(rows()).toEqual(["Apple", "Mango", "Zebra"]);
    expect(arrows("Title")).toContain("chevron-up");
    expect(arrows("Artist")).toBe("");

    await click(header("Title"));
    expect(rows()).toEqual(["Zebra", "Mango", "Apple"]);
    expect(arrows("Title")).toContain("chevron-down");

    await click(header("Title"));
    expect(rows()).toEqual(["Zebra", "Apple", "Mango"]);
    expect(arrows("Artist")).toContain("chevron-up");
  });

  it("sorts by format", async () => {
    const songs = [
      localSong(1, { local: { format: "WAV 24/48", tagged: true } }),
      localSong(2, { local: { format: "MP3 320", tagged: true } }),
    ];
    const { rows } = setup(localLibrary({ songs }));
    await click(header("Format"));
    expect(rows()).toEqual(["Song 2", "Song 1"]);
  });

  it("keeps the sort when the page is left and opened again", async () => {
    const { store, unmount } = setup(three());
    await click(header("Title"));
    unmount();
    const { rows } = setup(three(), store);
    expect(rows()).toEqual(["Apple", "Mango", "Zebra"]);
    expect(store.get(localSortAtom).column).toBe("NAME");
  });

  it("artists are plain text; only a real album is a link", async () => {
    const songs = [
      localSong(1),
      localSong(2, {
        title: "Loose",
        album: { id: 0, title: "No page", cover: "local:cd" },
      }),
    ];
    const { store } = setup(localLibrary({ songs }));
    expect(screen.getAllByText("Ada Winter")[0].className).not.toContain(
      "underline",
    );
    expect(screen.getByText("No page").className).not.toContain("underline");
    await click(screen.getByText("Slow Ferry"));
    expect(nav.navigateToAlbum.mock.calls[0][0]).toBe(ALBUM_ID);
    expect(store.get(currentTrackAtom)).toBeNull();
  });
});

describe("songs and albums without an artist tag", () => {
  const untagged = localSong(4, { title: "Tape", artist: undefined });
  const albums = [
    ...twoAlbums,
    localAlbum({ id: ALBUM_ID + 3, title: "Demos", artist: "Unknown artist" }),
  ];

  it("names the artist in the app's language, sorted and found under it", () => {
    const { rows, row } = setup(three({ songs: [...threeSongs, untagged] }));
    expect(rows()).toEqual(["Zebra", "Apple", "Mango", "Tape"]);
    expect(row("Tape").textContent).toContain("Unknown Artist");
    filter("unknown");
    expect(rows()).toEqual(["Tape"]);
  });

  it("names an album's artist the same way", async () => {
    setup(three({ albums }));
    await click(button("Albums"));
    const card = screen.getByText("Demos").closest(".group") as HTMLElement;
    expect(card.textContent).toContain("Unknown Artist");
    expect(card.textContent).not.toContain("Unknown artist");
    filter("unknown");
    expect(screen.getByText("Demos")).toBeTruthy();
    expect(screen.queryByText("Fruit")).toBeNull();
  });

  it("follows a change of language", async () => {
    const { row } = setup(three({ songs: [...threeSongs, untagged], albums }));
    await act(() => loadLanguage("de"));
    try {
      expect(row("Tape").textContent).toContain("Unbekannter Künstler");
      expect(screen.getByText("Auf diesem Computer")).toBeTruthy();
      expect(
        screen.getByText(/^4 Titel · 1 Ordner · Am .* um .* gescannt$/),
      ).toBeTruthy();
      await click(button("Alben"));
      const card = (title: string) =>
        screen.getByText(title).closest(".group") as HTMLElement;
      expect(card("Demos").textContent).toContain("Unbekannter Künstler");
      expect(card("Fruit").textContent).toContain("Verschiedene Künstler");
    } finally {
      await act(() => loadLanguage("en"));
    }
  });
});

describe("filter", () => {
  it("applies to the open tab, each with its own empty text", async () => {
    const { rows } = setup(three());
    filter("zebra");
    expect(rows()).toEqual(["Zebra"]);
    filter("nothing");
    expect(screen.getByText("No results")).toBeTruthy();
    expect(screen.getByText("No songs match “nothing”.")).toBeTruthy();
    expect(noButton("Play")).toBeNull();

    await click(button("Albums"));
    expect(screen.getByText("No albums match “nothing”.")).toBeTruthy();
    filter("various");
    expect(screen.getByText("Fruit")).toBeTruthy();
    expect(screen.queryByText("Animals")).toBeNull();
  });

  it("names what it looks through", async () => {
    setup(three());
    expect(
      screen.getByPlaceholderText("Filter on title, artist or album"),
    ).toBeTruthy();
    await click(button("Albums"));
    expect(
      screen.getByPlaceholderText("Filter on album or artist"),
    ).toBeTruthy();
  });
});

describe("playing", () => {
  const ids = (tracks: Track[]) => tracks.map((t) => t.id - LOCAL);

  it("Play takes the shown songs in their order", async () => {
    const { store } = setup(three());
    filter("fruit");
    await click(button("Play"));
    expect(store.get(currentTrackAtom)?.title).toBe("Apple");
    expect(ids(store.get(queueAtom))).toEqual([3]);
    expect(store.get(playbackSourceAtom)).toMatchObject({
      type: "local",
      id: "local",
      name: "Local",
    });
    expect(store.get(useTrackGainAtom)).toBe(true);
  });

  it("a click plays on from that song", async () => {
    const { store, row } = setup(three());
    await click(row("Apple"));
    expect(store.get(currentTrackAtom)?.title).toBe("Apple");
    expect(ids(store.get(queueAtom))).toEqual([3, 1]);
  });

  it("Shuffle plays every shown song", async () => {
    const { store } = setup(three());
    await click(button("Shuffle"));
    const all = [store.get(currentTrackAtom)!, ...store.get(queueAtom)];
    expect(ids(all).sort()).toEqual([1, 2, 3]);
  });

  it("Play on the Albums tab goes through the shown albums", async () => {
    const loose = localSong(9, { album: undefined });
    const { store } = setup(three({ songs: [...threeSongs, loose] }));
    await click(button("Albums"));
    await click(button("Play"));
    expect(store.get(currentTrackAtom)?.title).toBe("Zebra");
    expect(ids(store.get(queueAtom))).toEqual([2, 3]);
  });

  it("an album card plays that album at album loudness", async () => {
    const { store } = setup(three());
    await click(button("Albums"));
    await click(button("Play Fruit"));
    expect(store.get(currentTrackAtom)?.title).toBe("Apple");
    expect(ids(store.get(queueAtom))).toEqual([3]);
    expect(store.get(playbackSourceAtom)).toMatchObject({
      type: "local-album",
      id: ALBUM_ID + 1,
      name: "Fruit",
    });
    expect(store.get(useTrackGainAtom)).toBe(false);
  });
});

describe("albums", () => {
  it("shows cards without a heart that open the album", async () => {
    const albums = twoAlbums.map((a) => ({ ...a, cover: "local:card" }));
    const { container } = setup(three({ albums }));
    await click(button("Albums"));
    const card = screen.getByText("Fruit").closest(".group") as HTMLElement;
    expect(card.textContent).toContain("Various artists");
    fireEvent.mouseEnter(card);
    expect(container.querySelector(".lucide-heart")).toBeNull();
    await click(card);
    expect(nav.navigateToLocalAlbum).toHaveBeenCalledWith(ALBUM_ID + 1);
    expect(invoke).toHaveBeenCalledWith("get_image_bytes", {
      url: "local:card/320",
    });
  });

  it("adds cards as you scroll", async () => {
    const albums = Array.from({ length: 300 }, (_, i) =>
      localAlbum({ id: ALBUM_ID + i, title: `Album ${i}` }),
    );
    const { container } = setup(three({ albums }));
    await click(button("Albums"));
    const cards = () => container.querySelectorAll("h4").length;
    expect(cards()).toBe(120);
    act(() => reachEnd());
    act(() => reachEnd());
    expect(cards()).toBe(300);
  });
});

describe("a reload during a scan", () => {
  it("renders only the album cards that changed, which play the new songs", async () => {
    const { store } = setup(three());
    await click(button("Albums"));
    cardRendered.mockClear();

    const added = localSong(4, {
      title: "Banana",
      trackNumber: 9,
      album: album(1, "Fruit"),
    });
    const albums = [
      { ...twoAlbums[0], cover: "local:new" },
      { ...twoAlbums[1], songCount: 3 },
    ];
    act(() =>
      store.set(
        localLibraryAtom,
        three({ songs: [...threeSongs, added], albums }),
      ),
    );
    expect(cardRendered.mock.calls).toEqual([["Animals"]]);

    await click(button("Play Fruit"));
    expect(store.get(queueAtom).map((t) => t.title)).toEqual([
      "Mango",
      "Banana",
    ]);
  });

  const many = Array.from({ length: 200 }, (_, i) =>
    localSong(i + 1, { title: `Old ${i + 1}`, ...by("M") }),
  );
  const earlier = Array.from({ length: 100 }, (_, i) =>
    localSong(i + 1001, { title: `New ${i + 1}`, ...by("A") }),
  );

  it("keeps the selection and an open menu when songs come in above", async () => {
    const { store, row } = setup(localLibrary({ songs: many }));
    fireEvent.click(row("Old 2"), { ctrlKey: true });
    fireEvent.contextMenu(row("Old 3"));
    const menu = screen.getByText("Show in file manager");

    act(() =>
      store.set(
        localLibraryAtom,
        localLibrary({ songs: [...many, ...earlier] }),
      ),
    );
    expect(screen.getByText("New 1")).toBeTruthy();
    expect(screen.getByText("Show in file manager")).toBe(menu);
    expect(
      within(slot).getByRole("button", { name: "Play next" }),
    ).toBeTruthy();
    expect(slot.textContent).toMatch(/^1/);
    fireEvent.keyDown(window, { key: "Escape" });
    expect(screen.queryByText("Show in file manager")).toBeNull();
    expect(screen.queryByText("Old 3")).toBeNull();
  });

  it("a selected song that is gone leaves the selection", () => {
    const { store, row } = setup(three());
    fireEvent.click(row("Apple"), { ctrlKey: true });
    fireEvent.click(row("Mango"), { ctrlKey: true });
    act(() =>
      store.set(localLibraryAtom, three({ songs: threeSongs.slice(0, 2) })),
    );
    expect(
      within(slot).getByRole("button", { name: "Play next" }),
    ).toBeTruthy();
    expect(slot.textContent).toMatch(/^1/);
  });
});
