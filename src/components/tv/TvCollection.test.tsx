import { beforeEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, screen, within } from "@testing-library/react";
import {
  albumSortAtom,
  artistSortAtom,
  mixSortAtom,
  playlistSortAtom,
} from "../../atoms/favorites";
import {
  deletedPlaylistIdsAtom,
  movedPlaylistsAtom,
  renamedFoldersAtom,
} from "../../atoms/playlists";
import { saveForLaterKeysAtom } from "../../atoms/saveForLater";
import TvCollection from "./TvCollection";
import { menuForElement } from "./tvMenu";
import {
  rawFolderItem,
  rawPlaylistItem,
  renderTv,
  savedPage,
  setupTvTest,
  signedIn,
} from "./tvTestUtils";

setupTvTest();
const api = vi.hoisted(() => ({
  getPlaylistFolders: vi.fn(),
  getAllPlaylists: vi.fn(),
  getFavoriteAlbums: vi.fn(),
  getFavoriteArtists: vi.fn(),
  getFavoriteMixes: vi.fn(),
  getFavoriteVideos: vi.fn(),
  getSaveForLaterPage: vi.fn(),
  getSaveForLaterIds: vi.fn(),
}));
vi.mock("../../api/tidal", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../api/tidal")>()),
  ...api,
}));

beforeEach(() => {
  for (const m of Object.values(api)) m.mockReset();
  const none = { items: [], totalNumberOfItems: 0 };
  api.getPlaylistFolders.mockResolvedValue({
    items: [],
    totalNumberOfItems: 0,
    cursor: null,
  });
  api.getAllPlaylists.mockResolvedValue(none);
  api.getFavoriteAlbums.mockResolvedValue(none);
  api.getFavoriteArtists.mockResolvedValue(none);
  api.getFavoriteMixes.mockResolvedValue(none);
  api.getFavoriteVideos.mockResolvedValue([]);
  api.getSaveForLaterPage.mockResolvedValue(savedPage([]));
  api.getSaveForLaterIds.mockResolvedValue([]);
});

const playlistsRow = () =>
  screen.getByRole("heading", { name: "Playlists" }).closest("section")!;

it("lists folders and liked playlists from the collection folders", async () => {
  api.getPlaylistFolders.mockResolvedValue({
    items: [rawFolderItem("f1", "Road"), rawPlaylistItem("p9", "Liked one", 5)],
    totalNumberOfItems: 2,
    cursor: null,
  });
  const { nav } = renderTv(<TvCollection />, { store: signedIn(42) });
  expect(await screen.findByText("Liked one")).toBeTruthy();
  expect(api.getAllPlaylists).not.toHaveBeenCalled();
  expect(
    within(playlistsRow())
      .getAllByRole("button")
      .map((b) => b.textContent),
  ).toEqual([
    "Loved TracksYour favorite tracks",
    "Road0 playlists",
    expect.stringContaining("Liked one"),
  ]);
  fireEvent.click(screen.getByText("Road").closest("button")!);
  expect(vi.mocked(nav.run).mock.lastCall![0]).toEqual({
    kind: "open",
    view: {
      type: "list",
      title: "Road",
      source: { kind: "collection", what: "playlists", folderId: "f1" },
    },
  });
});

it("applies local playlist edits to the playlists row", async () => {
  api.getPlaylistFolders.mockResolvedValue({
    items: [
      rawFolderItem("f1", "Road", 2),
      rawPlaylistItem("p1", "Gone"),
      rawPlaylistItem("p2", "Kept"),
    ],
    totalNumberOfItems: 3,
    cursor: null,
  });
  const store = signedIn(42);
  store.set(deletedPlaylistIdsAtom, new Set(["p1"]));
  store.set(renamedFoldersAtom, new Map([["f1", "Road trips"]]));
  renderTv(<TvCollection />, { store });
  expect(await screen.findByText("Kept")).toBeTruthy();
  expect(screen.queryByText("Gone")).toBeNull();
  expect(screen.getByText("Road trips")).toBeTruthy();
});

it("rows use the saved sorts", async () => {
  const store = signedIn(42);
  store.set(albumSortAtom, { order: "NAME", direction: "ASC" });
  store.set(artistSortAtom, { order: "NAME", direction: "DESC" });
  store.set(mixSortAtom, { order: "DATE", direction: "ASC" });
  store.set(playlistSortAtom, { order: "NAME", direction: "ASC" });
  renderTv(<TvCollection />, { store });
  expect(await screen.findByText("Loved Tracks")).toBeTruthy();
  expect(api.getFavoriteAlbums.mock.lastCall).toEqual([
    42,
    0,
    50,
    "NAME",
    "ASC",
  ]);
  expect(api.getFavoriteArtists.mock.lastCall).toEqual([
    42,
    0,
    50,
    "NAME",
    "DESC",
  ]);
  expect(api.getFavoriteMixes.mock.lastCall).toEqual([0, 50, "DATE", "ASC"]);
  expect(api.getPlaylistFolders.mock.lastCall!.slice(0, 5)).toEqual([
    "root",
    0,
    50,
    "NAME",
    "ASC",
  ]);
  expect(api.getFavoriteAlbums).toHaveBeenCalledTimes(1);
});

it("offers View all when the playlists page has a cursor", async () => {
  api.getPlaylistFolders.mockResolvedValue({
    items: [rawPlaylistItem("p1", "One")],
    totalNumberOfItems: 1,
    cursor: "next",
  });
  const { nav } = renderTv(<TvCollection />, { store: signedIn(42) });
  await screen.findByText("One");
  fireEvent.click(
    within(playlistsRow()).getByText("View all").closest("button")!,
  );
  expect(vi.mocked(nav.run).mock.lastCall![0]).toEqual({
    kind: "open",
    view: {
      type: "list",
      title: "Playlists",
      source: { kind: "collection", what: "playlists" },
    },
  });
});

it("a row shows its first 10 cards, then View all opens the whole list", async () => {
  const albums = (n: number) =>
    Array.from({ length: n }, (_, i) => ({
      id: i + 1,
      title: `Album ${i + 1}`,
      cover: "c",
    }));
  api.getFavoriteAlbums.mockResolvedValue({
    items: albums(12),
    totalNumberOfItems: 12,
  });
  api.getFavoriteArtists.mockResolvedValue({
    items: [{ id: 7, name: "Only artist", picture: "p" }],
    totalNumberOfItems: 1,
  });
  const { nav } = renderTv(<TvCollection />, { store: signedIn(42) });
  await screen.findByText("Album 1");
  const row = (name: string) =>
    within(screen.getByRole("heading", { name }).closest("section")!);
  const titles = row("Albums")
    .getAllByRole("button")
    .map((b) => b.textContent);
  expect(titles).toHaveLength(11);
  expect(titles[9]).toContain("Album 10");
  expect(titles[10]).toBe("View all");
  expect(screen.queryByText("Album 11")).toBeNull();
  expect(row("Artists").queryByText("View all")).toBeNull();
  fireEvent.click(row("Albums").getByText("View all").closest("button")!);
  expect(vi.mocked(nav.run).mock.lastCall![0]).toEqual({
    kind: "open",
    view: {
      type: "list",
      title: "Albums",
      source: { kind: "collection", what: "albums" },
    },
  });
});

it("a playlist card's menu is opened from the top level, and a move hides it at once", async () => {
  api.getPlaylistFolders.mockResolvedValue({
    items: [rawPlaylistItem("p1", "Moving"), rawPlaylistItem("p2", "Kept")],
    totalNumberOfItems: 2,
    cursor: null,
  });
  const { nav, store } = renderTv(<TvCollection />, { store: signedIn(42) });
  menuForElement((await screen.findByText("Moving")).closest("button")!)!();
  expect(vi.mocked(nav.mediaMenu).mock.lastCall).toEqual([
    expect.objectContaining({ uuid: "p1" }),
    false,
    { folderId: "root" },
  ]);
  const calls = api.getPlaylistFolders.mock.calls.length;
  act(() => store.set(movedPlaylistsAtom, new Map([["p1", "root"]])));
  expect(screen.queryByText("Moving")).toBeNull();
  expect(screen.getByText("Kept")).toBeTruthy();
  expect(api.getPlaylistFolders.mock.calls.length).toBe(calls);
});

describe("Save for Later row", () => {
  const savedRow = () =>
    screen
      .queryByRole("heading", { name: "Save for Later" })
      ?.closest("section") ?? null;
  const signedInWithSaved = () => {
    const store = signedIn(42);
    store.set(saveForLaterKeysAtom, new Set());
    return store;
  };

  it("is hidden when nothing is saved", async () => {
    renderTv(<TvCollection />, { store: signedInWithSaved() });
    await screen.findByText("Loved Tracks");
    expect(savedRow()).toBeNull();
  });

  it("comes last, newest first, labels each kind, and opens or plays it", async () => {
    api.getSaveForLaterPage.mockResolvedValue(
      savedPage(
        [
          ["tracks", "1", "Song"],
          ["albums", "2", "Record"],
          ["tracks", "3", "Other song"],
        ],
        "c2",
      ),
    );
    const { nav } = renderTv(<TvCollection />, { store: signedInWithSaved() });
    await screen.findByText("Record");
    const headings = screen.getAllByRole("heading");
    expect(headings[headings.length - 1].textContent).toBe("Save for Later");
    const row = within(savedRow()!);
    expect(row.getAllByText(/^(Track|Album)$/).map((e) => e.textContent)).toEqual(
      ["Track", "Album", "Track"],
    );
    expect(row.getAllByRole("button").map((b) => b.textContent)).toEqual([
      expect.stringContaining("Song"),
      expect.stringContaining("Record"),
      expect.stringContaining("Other song"),
      "View all",
    ]);
    fireEvent.click(row.getByText("Other song").closest("button")!);
    const [action, queue] = vi.mocked(nav.run).mock.lastCall!;
    expect(action).toMatchObject({ kind: "playTrack", track: { id: 3 } });
    expect(queue).toMatchObject({
      tracks: [{ id: 1 }, { id: 3 }],
      name: "Save for Later",
      id: "save-for-later",
      type: "save-for-later",
    });
    fireEvent.click(row.getByText("Record").closest("button")!);
    expect(vi.mocked(nav.run).mock.lastCall![0]).toMatchObject({
      kind: "open",
      view: { type: "album", id: 2 },
    });
    fireEvent.click(row.getByText("View all").closest("button")!);
    expect(vi.mocked(nav.run).mock.lastCall![0]).toEqual({
      kind: "open",
      view: {
        type: "list",
        title: "Save for Later",
        source: { kind: "saveForLater" },
      },
    });
  });

  it("cards open their menus, and a removed item goes at once", async () => {
    api.getSaveForLaterPage.mockResolvedValue(
      savedPage([
        ["tracks", "1", "Song"],
        ["albums", "2", "Record"],
      ]),
    );
    const { nav, store } = renderTv(<TvCollection />, {
      store: signedInWithSaved(),
    });
    const row = within(await waitForRow());
    expect(row.queryByText("View all")).toBeNull();
    menuForElement(row.getByText("Song").closest("button")!)!();
    expect(vi.mocked(nav.trackMenu).mock.lastCall![0]).toMatchObject({
      id: 1,
    });
    menuForElement(row.getByText("Record").closest("button")!)!();
    expect(vi.mocked(nav.mediaMenu).mock.lastCall![0]).toMatchObject({
      type: "album",
      id: 2,
    });
    expect([...store.get(saveForLaterKeysAtom)!]).toEqual([
      "tracks:1",
      "albums:2",
    ]);
    act(() => store.set(saveForLaterKeysAtom, new Set(["albums:2"])));
    expect(screen.queryByText("Song")).toBeNull();
    act(() => store.set(saveForLaterKeysAtom, new Set()));
    expect(savedRow()).toBeNull();
  });

  it("a failing Save for Later leaves the other rows", async () => {
    api.getSaveForLaterPage.mockRejectedValue(new Error("no"));
    api.getFavoriteAlbums.mockResolvedValue({
      items: [{ id: 9, title: "Kept album", cover: "c" }],
      totalNumberOfItems: 1,
    });
    renderTv(<TvCollection />, { store: signedInWithSaved() });
    expect(await screen.findByText("Kept album")).toBeTruthy();
    expect(savedRow()).toBeNull();
  });

  async function waitForRow() {
    await screen.findByText("Record");
    return savedRow()!;
  }
});
