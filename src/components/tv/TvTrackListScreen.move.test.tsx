import { beforeEach, expect, it, vi } from "vitest";
import { act, fireEvent, screen, within } from "@testing-library/react";
import type { ReactNode } from "react";
import { trackSortPrefsAtom } from "../../atoms/favorites";
import type { Track } from "../../types";
import TvTrackListScreen from "./TvTrackListScreen";
import { TvScreenContext } from "./TvNavContext";
import { menuForElement, type TvMenuItem, type TvMenuSpec } from "./tvMenu";
import {
  deferred,
  mkTrack,
  mockInvoke,
  pressKey,
  renderTv,
  setupTvTest,
  signedIn,
  type TvStore,
} from "./tvTestUtils";
import { invoke } from "@tauri-apps/api/core";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
const api = vi.hoisted(() => ({
  getAlbumPage: vi.fn(),
  getPlaylistDetails: vi.fn(),
  getPlaylistTracksPage: vi.fn(),
  getPlaylistRecommendations: vi.fn(async () => ({ items: [] as Track[] })),
}));
vi.mock("../../api/tidal", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../api/tidal")>()),
  ...api,
}));

setupTvTest();

const [a, b, c, d] = [mkTrack(1), mkTrack(2), mkTrack(3), mkTrack(4)];

const handlers = {
  move_playlist_entries: () => ({ moved: 1, error: null }),
  get_playlist_folders: () => ({
    items: [],
    totalNumberOfItems: 0,
    cursor: null,
  }),
};

beforeEach(() => {
  for (const m of Object.values(api)) m.mockReset();
  api.getPlaylistRecommendations.mockResolvedValue({ items: [] });
  api.getPlaylistDetails.mockResolvedValue({
    uuid: "p",
    title: "P",
    numberOfTracks: 4,
    creator: { id: 42 },
  });
  api.getPlaylistTracksPage.mockResolvedValue({
    items: [a, b, c, d],
    totalNumberOfItems: 4,
  });
  mockInvoke(handlers);
});

const rowButton = (title: string) => screen.getByText(title).closest("button")!;
const rowFor = (title: string) =>
  screen.getByText(title).closest(".tv-track-row") as HTMLElement;
const rowMore = (title: string) =>
  within(rowFor(title)).getByRole("button", { name: "More options" });
const order = () =>
  Array.from(document.querySelectorAll(".tv-track-row")).map(
    (el) => el.textContent!.match(/T\d/)![0],
  );
const live = () => document.querySelector("[aria-live]") as HTMLElement | null;
const moves = () =>
  vi
    .mocked(invoke)
    .mock.calls.filter(([cmd]) => cmd === "move_playlist_entries")
    .map(([, x]) => x);
const entry = (t: Track) => ({
  trackId: t.id,
  itemId: t.itemUuid,
  itemType: undefined,
});
const focusedTitle = () =>
  (document.activeElement as HTMLElement | null)?.textContent?.match(
    /T\d/,
  )?.[0];

function Shown({ active, children }: { active: boolean; children: ReactNode }) {
  return (
    <TvScreenContext.Provider value={{ active, element: () => null }}>
      {children}
    </TvScreenContext.Provider>
  );
}

const playlist = (active = true) => (
  <Shown active={active}>
    <TvTrackListScreen view={{ type: "playlist", uuid: "p" }} />
  </Shown>
);

async function openPlaylist(store: TvStore = signedIn(42)) {
  const r = renderTv(playlist(), { store });
  await screen.findByText("T4");
  return r;
}

const item = (spec: TvMenuSpec | TvMenuItem[], label: string) =>
  (Array.isArray(spec) ? spec : spec.items).find((i) => i.label === label);

type Nav = ReturnType<typeof renderTv>["nav"];

/** The row's own menu entries (its More options button). */
function songMenu(nav: Nav, title: string) {
  fireEvent.click(rowMore(title));
  return vi.mocked(nav.trackMenu).mock.lastCall![1]!;
}

function select(nav: Nav, ...titles: string[]) {
  act(() => void item(songMenu(nav, titles[0]), "Select")!.onSelect!());
  for (const t of titles.slice(1)) fireEvent.click(rowButton(t));
}

/** The selection's menu entries (the Menu key on a row). */
function selectionMenu(nav: Nav) {
  menuForElement(rowButton("T1"))!();
  return vi.mocked(nav.tracksMenu).mock.lastCall![1]!;
}

async function choose(extra: TvMenuItem[], label: string) {
  const sub = (await item(extra, "Move")!.submenu!()) as TvMenuSpec;
  await act(async () => {
    await item(sub, label)!.onSelect!();
  });
}

const press = (key: string) => pressKey(document.activeElement!, { key });

it("own playlists offer Move with top, a spot and bottom", async () => {
  const { nav } = await openPlaylist();
  const extra = songMenu(nav, "T2");
  expect(extra.map((i) => i.label)).toEqual([
    "Select",
    "Move",
    "Remove from this playlist",
  ]);
  const sub = (await item(extra, "Move")!.submenu!()) as TvMenuSpec;
  expect(sub.items.map((i) => i.label)).toEqual([
    "Move to top",
    "Move to a spot…",
    "Move to bottom",
  ]);

  select(nav, "T1", "T3");
  expect(selectionMenu(nav).map((i) => i.label)).toEqual([
    "Move",
    "Remove from this playlist",
    "Stop selecting",
  ]);
});

it("albums and others' playlists offer no Move", async () => {
  api.getPlaylistDetails.mockResolvedValue({
    uuid: "p",
    title: "P",
    numberOfTracks: 4,
    creator: { id: 7 },
  });
  const { nav } = await openPlaylist();
  expect(item(songMenu(nav, "T2"), "Move")).toBeUndefined();
  select(nav, "T1");
  expect(item(selectionMenu(nav), "Move")).toBeUndefined();
});

it("an album offers no Move", async () => {
  api.getAlbumPage.mockResolvedValue({
    page: { album: { id: 5, title: "LP", cover: "c" }, tracks: [a, b] },
  });
  const { nav } = renderTv(
    <TvTrackListScreen view={{ type: "album", id: 5 }} />,
  );
  await screen.findByText("T2");
  expect(item(songMenu(nav, "T2"), "Move")).toBeUndefined();
});

it("a sorted playlist shows Move greyed out", async () => {
  const store = signedIn(42);
  store.set(trackSortPrefsAtom, { p: { order: "NAME", direction: "ASC" } });
  const { nav } = await openPlaylist(store);
  const single = songMenu(nav, "T2");
  select(nav, "T1");
  for (const extra of [single, selectionMenu(nav)]) {
    const move = item(extra, "Move")!;
    expect(move.disabled).toBe(true);
    expect(move.detail).toBe("Only in playlist order");
    expect(move.submenu).toBeUndefined();
    expect(move.onSelect).toBeUndefined();
  }
});

it("move to top moves the selection in one write", async () => {
  const { nav } = await openPlaylist();
  select(nav, "T2", "T4");
  await choose(selectionMenu(nav), "Move to top");
  expect(order()).toEqual(["T2", "T4", "T1", "T3"]);
  expect(moves()).toEqual([
    {
      playlistId: "p",
      steps: [{ entries: [entry(b), entry(d)], positionBefore: "entry-1" }],
    },
  ]);
  expect(await screen.findByText("Moved 2 songs")).toBeTruthy();
  expect(live()!.textContent).toBe("");
  expect(rowFor("T2").hasAttribute("data-selected")).toBe(false);
  await vi.waitFor(() => expect(focusedTitle()).toBe("T2"));
  // Its own write: no reload.
  expect(api.getPlaylistTracksPage).toHaveBeenCalledTimes(1);
});

it("move to bottom of one song", async () => {
  const { nav } = await openPlaylist();
  await choose(songMenu(nav, "T1"), "Move to bottom");
  expect(order()).toEqual(["T2", "T3", "T4", "T1"]);
  expect(moves()).toEqual([
    { playlistId: "p", steps: [{ entries: [entry(a)], positionBefore: null }] },
  ]);
  expect(await screen.findByText("Moved 1 song")).toBeTruthy();
});

it("move to a spot carries the song with the arrows and drops it with A", async () => {
  const { nav } = await openPlaylist();
  await choose(songMenu(nav, "T1"), "Move to a spot…");
  expect(live()!.textContent).toBe("Moving 1 song↑↓moveAdrop hereBcancel");
  expect(live()!.querySelector("[data-tv-focusable]")).toBeNull();
  expect(focusedTitle()).toBe("T1");

  expect(press("ArrowDown").defaultPrevented).toBe(true);
  expect(press("ArrowDown").defaultPrevented).toBe(true);
  expect(order()).toEqual(["T2", "T3", "T1", "T4"]);
  expect(focusedTitle()).toBe("T1");
  expect(rowFor("T1").hasAttribute("data-carried")).toBe(true);
  expect(moves()).toEqual([]);

  expect(press("Enter").defaultPrevented).toBe(true);
  await vi.waitFor(() => expect(moves()).toHaveLength(1));
  expect(moves()).toEqual([
    {
      playlistId: "p",
      steps: [{ entries: [entry(a)], positionBefore: "entry-4" }],
    },
  ]);
  expect(await screen.findByText("Moved 1 song")).toBeTruthy();
  expect(live()!.textContent).toBe("");
  expect(rowFor("T1").hasAttribute("data-carried")).toBe(false);
  // A plays again.
  fireEvent.click(rowButton("T2"));
  expect(nav.playSource).toHaveBeenCalled();
});

it("a carried selection gathers where its first song is, and B puts it back", async () => {
  const { nav } = await openPlaylist();
  select(nav, "T1", "T3");
  await choose(selectionMenu(nav), "Move to a spot…");
  expect(order()).toEqual(["T1", "T3", "T2", "T4"]);
  expect(live()!.textContent).toBe("Moving 2 songs↑↓moveAdrop hereBcancel");
  press("ArrowDown");
  expect(order()).toEqual(["T2", "T1", "T3", "T4"]);
  expect(focusedTitle()).toBe("T1");

  expect(press("Escape").defaultPrevented).toBe(true);
  expect(order()).toEqual(["T1", "T2", "T3", "T4"]);
  expect(focusedTitle()).toBe("T1");
  expect(live()!.textContent).toBe("");
  expect(rowFor("T1").hasAttribute("data-selected")).toBe(false);
  expect(moves()).toEqual([]);
});

it("dropping a block back where it was sends nothing", async () => {
  const { nav } = await openPlaylist();
  await choose(songMenu(nav, "T2"), "Move to a spot…");
  press("ArrowDown");
  press("ArrowUp");
  press("Enter");
  expect(order()).toEqual(["T1", "T2", "T3", "T4"]);
  expect(live()!.textContent).toBe("");
  expect(moves()).toEqual([]);
});

it("the arrows stop at the top, and other keys do nothing while carrying", async () => {
  const { nav } = await openPlaylist();
  await choose(songMenu(nav, "T1"), "Move to a spot…");
  press("ArrowUp");
  expect(order()).toEqual(["T1", "T2", "T3", "T4"]);
  const calls = vi.mocked(nav.trackMenu).mock.calls.length;
  for (const key of ["ContextMenu", "ArrowLeft", "ArrowRight"]) {
    expect(press(key).defaultPrevented).toBe(true);
  }
  expect(vi.mocked(nav.trackMenu).mock.calls.length).toBe(calls);
  expect(live()!.textContent).toContain("Moving 1 song");
  expect(focusedTitle()).toBe("T1");
});

it("at the last loaded row the arrows wait for the next page", async () => {
  const next = deferred<{ items: Track[]; totalNumberOfItems: number }>();
  api.getPlaylistTracksPage
    .mockResolvedValueOnce({ items: [a, b, c], totalNumberOfItems: 101 })
    .mockReturnValueOnce(next.promise);
  const { nav } = renderTv(playlist(), { store: signedIn(42) });
  await screen.findByText("T3");
  await choose(songMenu(nav, "T3"), "Move to a spot…");
  press("ArrowDown");
  expect(order()).toEqual(["T1", "T2", "T3"]);
  expect(api.getPlaylistTracksPage).toHaveBeenCalledTimes(2);
  expect(api.getPlaylistTracksPage.mock.lastCall![1]).toBe(100);
  await act(async () => next.resolve({ items: [d], totalNumberOfItems: 101 }));
  expect(order()).toEqual(["T1", "T2", "T3", "T4"]);
  press("ArrowDown");
  expect(order()).toEqual(["T1", "T2", "T4", "T3"]);
  expect(focusedTitle()).toBe("T3");
  press("Escape");
  expect(order()).toEqual(["T1", "T2", "T3", "T4"]);
});

it("dropped after the last loaded row, the rest loads before the write", async () => {
  const next = deferred<{ items: Track[]; totalNumberOfItems: number }>();
  api.getPlaylistTracksPage
    .mockResolvedValueOnce({ items: [a, b, c], totalNumberOfItems: 101 })
    .mockReturnValueOnce(next.promise);
  const { nav } = renderTv(playlist(), { store: signedIn(42) });
  await screen.findByText("T3");
  await choose(songMenu(nav, "T2"), "Move to a spot…");
  press("ArrowDown");
  expect(order()).toEqual(["T1", "T3", "T2"]);
  press("Enter");
  expect(moves()).toEqual([]);
  await act(async () => next.resolve({ items: [d], totalNumberOfItems: 101 }));
  await vi.waitFor(() => expect(moves()).toHaveLength(1));
  expect(moves()).toEqual([
    {
      playlistId: "p",
      steps: [{ entries: [entry(b)], positionBefore: "entry-4" }],
    },
  ]);
  expect(order()).toEqual(["T1", "T3", "T2", "T4"]);
});

it("another move made while a drop waits for the rest reloads instead of writing", async () => {
  const next = deferred<{ items: Track[]; totalNumberOfItems: number }>();
  api.getPlaylistTracksPage
    .mockResolvedValueOnce({ items: [a, b, c], totalNumberOfItems: 101 })
    .mockReturnValueOnce(next.promise);
  const { nav } = renderTv(playlist(), { store: signedIn(42) });
  await screen.findByText("T3");
  await choose(songMenu(nav, "T2"), "Move to a spot…");
  press("ArrowDown");
  press("Enter");
  await choose(songMenu(nav, "T2"), "Move to top");
  expect(order()).toEqual(["T2", "T1", "T3"]);
  expect(moves()).toHaveLength(1);

  await act(async () => next.resolve({ items: [d], totalNumberOfItems: 101 }));
  expect(await screen.findByText("Couldn't move 1 song")).toBeTruthy();
  expect(moves()).toEqual([
    {
      playlistId: "p",
      steps: [{ entries: [entry(b)], positionBefore: "entry-1" }],
    },
  ]);
  await vi.waitFor(() =>
    expect(api.getPlaylistTracksPage).toHaveBeenCalledTimes(3),
  );
});

it("another move made while Move to bottom waits for the rest reloads instead of writing", async () => {
  const next = deferred<{ items: Track[]; totalNumberOfItems: number }>();
  api.getPlaylistTracksPage
    .mockResolvedValueOnce({ items: [a, b, c], totalNumberOfItems: 101 })
    .mockReturnValueOnce(next.promise);
  const { nav } = renderTv(playlist(), { store: signedIn(42) });
  await screen.findByText("T3");
  const bottom = choose(songMenu(nav, "T1"), "Move to bottom");
  await choose(songMenu(nav, "T3"), "Move to top");
  expect(moves()).toHaveLength(1);

  await act(async () => next.resolve({ items: [d], totalNumberOfItems: 101 }));
  await bottom;
  expect(await screen.findByText("Couldn't move 1 song")).toBeTruthy();
  expect(moves()).toEqual([
    {
      playlistId: "p",
      steps: [{ entries: [entry(c)], positionBefore: "entry-1" }],
    },
  ]);
  await vi.waitFor(() =>
    expect(api.getPlaylistTracksPage).toHaveBeenCalledTimes(3),
  );
});

it("a failed move says so and reloads the rows", async () => {
  const quiet = vi.spyOn(console, "error").mockImplementation(() => {});
  try {
    mockInvoke({
      ...handlers,
      move_playlist_entries: () => ({
        moved: 0,
        error: { status: 500, body: "x" },
      }),
    });
    const { nav } = await openPlaylist();
    select(nav, "T3", "T4");
    await choose(selectionMenu(nav), "Move to top");
    expect(await screen.findByText("Couldn't move 2 songs")).toBeTruthy();
    await vi.waitFor(() =>
      expect(api.getPlaylistTracksPage).toHaveBeenCalledTimes(2),
    );
    await vi.waitFor(() => expect(order()).toEqual(["T1", "T2", "T3", "T4"]));
  } finally {
    quiet.mockRestore();
  }
});

it("leaving the screen while carrying puts the songs back", async () => {
  const { nav, rerender } = await openPlaylist();
  await choose(songMenu(nav, "T1"), "Move to a spot…");
  press("ArrowDown");
  rerender(playlist(false));
  rerender(playlist(true));
  expect(order()).toEqual(["T1", "T2", "T3", "T4"]);
  expect(live()!.textContent).toBe("");
  expect(moves()).toEqual([]);
});
