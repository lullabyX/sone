import { beforeEach, expect, it, vi } from "vitest";
import { act, fireEvent, screen, within } from "@testing-library/react";
import type { ReactNode } from "react";
import { allowExplicitAtom } from "../../atoms/playback";
import { favoriteTrackIdsAtom } from "../../atoms/favorites";
import type { Track } from "../../types";
import TvTrackListScreen from "./TvTrackListScreen";
import { TvScreenContext } from "./TvNavContext";
import { menuForElement, type TvMenuItem, type TvMenuSpec } from "./tvMenu";
import {
  mkTrack,
  mockInvoke,
  pressKey,
  renderTv,
  setupTvTest,
  signedIn,
} from "./tvTestUtils";
import { invoke } from "@tauri-apps/api/core";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
const api = vi.hoisted(() => ({
  getAlbumPage: vi.fn(),
  getPlaylistDetails: vi.fn(),
  getPlaylistTracksPage: vi.fn(),
  getPlaylistRecommendations: vi.fn(async () => ({ items: [] as Track[] })),
  getFavoriteTracks: vi.fn(),
}));
vi.mock("../../api/tidal", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../api/tidal")>()),
  ...api,
}));

setupTvTest();

const [a, b, c] = [mkTrack(1), mkTrack(2), mkTrack(3)];

beforeEach(() => {
  for (const m of Object.values(api)) m.mockReset();
  api.getPlaylistRecommendations.mockResolvedValue({ items: [] });
  api.getPlaylistDetails.mockResolvedValue({
    uuid: "p",
    title: "P",
    numberOfTracks: 3,
    creator: { id: 42 },
  });
  api.getPlaylistTracksPage.mockResolvedValue({
    items: [a, b, c],
    totalNumberOfItems: 3,
  });
  mockInvoke({
    remove_playlist_entries: ({
      entries,
    }: {
      entries: { trackId: number }[];
    }) => ({
      removed: entries.map((e, index) => ({
        trackId: e.trackId,
        itemType: null,
        addedAt: null,
        index,
      })),
      skipped: 0,
      error: null,
    }),
    get_playlist_folders: () => ({
      items: [],
      totalNumberOfItems: 0,
      cursor: null,
    }),
  });
});

const rowButton = (title: string) => screen.getByText(title).closest("button")!;
const rowFor = (title: string) =>
  screen.getByText(title).closest(".tv-track-row") as HTMLElement;
const rowMore = (title: string) =>
  within(rowFor(title)).getByRole("button", { name: "More options" });
const isTicked = (title: string) =>
  within(rowFor(title)).queryByLabelText("Selected") !== null;
const banner = () => screen.queryByText(/^\d+ selected$/);

function Shown({ active, children }: { active: boolean; children: ReactNode }) {
  return (
    <TvScreenContext.Provider value={{ active, element: () => null }}>
      {children}
    </TvScreenContext.Provider>
  );
}

async function openPlaylist(active = true) {
  const r = renderTv(
    <Shown active={active}>
      <TvTrackListScreen view={{ type: "playlist", uuid: "p" }} />
    </Shown>,
    { store: signedIn(42) },
  );
  await screen.findByText("T3");
  return r;
}

const item = (spec: TvMenuSpec | TvMenuItem[], label: string) =>
  (Array.isArray(spec) ? spec : spec.items).find((i) => i.label === label);

/** "Select" from the row's own menu (its More options button). */
function selectFromMenu(
  nav: ReturnType<typeof renderTv>["nav"],
  title: string,
) {
  fireEvent.click(rowMore(title));
  const extra = vi.mocked(nav.trackMenu).mock.lastCall![1]!;
  act(() => void item(extra, "Select")!.onSelect!());
}

it("select from the menu then A toggles instead of playing", async () => {
  const { nav } = await openPlaylist();
  selectFromMenu(nav, "T2");
  expect(isTicked("T2")).toBe(true);
  expect(banner()!.textContent).toBe("1 selected");
  fireEvent.click(rowButton("T3"));
  expect(isTicked("T3")).toBe(true);
  expect(banner()!.textContent).toBe("2 selected");
  fireEvent.click(rowButton("T2"));
  expect(isTicked("T2")).toBe(false);
  expect(banner()!.textContent).toBe("1 selected");
  expect(nav.playSource).not.toHaveBeenCalled();
  // The last one unticked ends selecting: A plays again.
  fireEvent.click(rowButton("T3"));
  expect(banner()).toBeNull();
  fireEvent.click(rowButton("T1"));
  expect(vi.mocked(nav.playSource).mock.lastCall![1]).toEqual({ startAt: a });
});

it("A plays the song when nothing is selected", async () => {
  const { nav } = await openPlaylist();
  fireEvent.click(rowButton("T2"));
  expect(vi.mocked(nav.playSource).mock.lastCall![1]).toEqual({ startAt: b });
  expect(isTicked("T2")).toBe(false);
});

it("the banner shows the count and the keys, and is never focused", async () => {
  const { nav } = await openPlaylist();
  selectFromMenu(nav, "T1");
  const live = banner()!.closest("[aria-live]") as HTMLElement;
  expect(live.getAttribute("aria-live")).toBe("polite");
  expect(live.textContent).toBe("1 selectedAselect/unselectXactionsBdone");
  expect(live.querySelector("[data-tv-focusable]")).toBeNull();
});

it("back clears the selection before leaving", async () => {
  const { nav } = await openPlaylist();
  selectFromMenu(nav, "T1");
  fireEvent.click(rowButton("T2"));
  for (const key of ["Escape", "BrowserBack", "GoBack", "Backspace"]) {
    if (!banner()) selectFromMenu(nav, "T1");
    const e = pressKey(rowButton("T2"), { key });
    expect(e.defaultPrevented).toBe(true);
    expect(banner()).toBeNull();
    expect(isTicked("T1")).toBe(false);
  }
  // Nothing selected: Back goes on to the app, which leaves the screen.
  expect(pressKey(rowButton("T2"), { key: "Escape" }).defaultPrevented).toBe(
    false,
  );
});

it("back ends selecting from the side panel too", async () => {
  const { nav } = await openPlaylist();
  selectFromMenu(nav, "T1");
  for (const name of ["Play", "Shuffle"]) {
    if (!banner()) selectFromMenu(nav, "T1");
    const e = pressKey(screen.getByRole("button", { name }), { key: "Escape" });
    expect(e.defaultPrevented).toBe(true);
    expect(banner()).toBeNull();
    expect(isTicked("T1")).toBe(false);
  }
  // Nothing selected: Back from the panel goes on to the app.
  expect(
    pressKey(screen.getByRole("button", { name: "Play" }), { key: "Escape" })
      .defaultPrevented,
  ).toBe(false);
});

it("back in a text field on the screen is left to the field", async () => {
  const { nav } = await openPlaylist();
  selectFromMenu(nav, "T1");
  const field = document.createElement("input");
  screen.getByRole("button", { name: "Play" }).after(field);
  expect(pressKey(field, { key: "Backspace" }).defaultPrevented).toBe(false);
  expect(banner()).not.toBeNull();
  field.remove();
});

it("the banner counts selected songs the filter hides", async () => {
  api.getFavoriteTracks.mockResolvedValue({
    items: [mkTrack(1, { title: "Blue" }), b, c],
    totalNumberOfItems: 3,
  });
  const store = signedIn(42);
  store.set(favoriteTrackIdsAtom, new Set([1, 2, 3]));
  const { nav } = renderTv(<TvTrackListScreen view={{ type: "favorites" }} />, {
    store,
    nav: { prompt: vi.fn(async () => "blue") },
  });
  await screen.findByText("T3");
  selectFromMenu(nav, "Blue");
  fireEvent.click(rowButton("T2"));
  const live = banner()!.closest("[aria-live]") as HTMLElement;
  expect(live.textContent).not.toContain("hidden");

  fireEvent.click(screen.getByRole("button", { name: "Filter" }));
  await screen.findByText(/Filter: “blue”/);
  expect(banner()!.textContent).toBe("2 selected");
  expect(live.textContent).toContain("· 1 hidden by filter");

  fireEvent.click(screen.getByRole("button", { name: "Clear" }));
  expect(live.textContent).not.toContain("hidden");
});

it("back with nothing selected is left to the app", async () => {
  await openPlaylist();
  expect(
    pressKey(rowButton("T1"), { key: "BrowserBack" }).defaultPrevented,
  ).toBe(false);
});

it("menu key opens actions for the selection", async () => {
  const { nav } = await openPlaylist();
  selectFromMenu(nav, "T3");
  fireEvent.click(rowButton("T1"));
  // Long press / the Menu key on any row, even one not selected.
  const build = menuForElement(rowButton("T2"));
  build!();
  const [tracks, extra] = vi.mocked(nav.tracksMenu).mock.lastCall!;
  // In list order, not the order they were picked.
  expect(tracks).toEqual([a, c]);
  expect(extra!.map((i) => i.label)).toEqual([
    "Move",
    "Remove from this playlist",
    "Stop selecting",
  ]);
  // The row's own More options opens the same.
  fireEvent.click(rowMore("T2"));
  expect(vi.mocked(nav.tracksMenu).mock.lastCall![0]).toEqual([a, c]);
  act(() => void item(extra!, "Stop selecting")!.onSelect!());
  expect(banner()).toBeNull();
  expect(isTicked("T1")).toBe(false);
});

it("only your own playlist offers Remove for the selection", async () => {
  api.getAlbumPage.mockResolvedValue({
    page: { album: { id: 5, title: "LP", cover: "c" }, tracks: [a, b] },
  });
  const { nav } = renderTv(
    <TvTrackListScreen view={{ type: "album", id: 5 }} />,
  );
  await screen.findByText("T2");
  selectFromMenu(nav, "T1");
  menuForElement(rowButton("T1"))!();
  expect(
    vi.mocked(nav.tracksMenu).mock.lastCall![1]!.map((i) => i.label),
  ).toEqual(["Stop selecting"]);
});

it("remove asks first and removes all selected", async () => {
  const { nav } = await openPlaylist();
  selectFromMenu(nav, "T1");
  fireEvent.click(rowButton("T3"));
  menuForElement(rowButton("T3"))!();
  const extra = vi.mocked(nav.tracksMenu).mock.lastCall![1]!;
  const confirm = (await item(extra, "Remove from this playlist")!
    .submenu!()) as TvMenuSpec;
  // Nothing is removed until the question is answered.
  expect(
    vi.mocked(invoke).mock.calls.some(([c]) => c === "remove_playlist_entries"),
  ).toBe(false);
  expect(confirm.title).toBe("Remove 2 songs?");
  expect(confirm.items.map((i) => i.label)).toEqual(["Cancel", "Remove"]);
  await act(async () => {
    await item(confirm, "Remove")!.onSelect!();
  });
  expect(screen.queryByText("T1")).toBeNull();
  expect(screen.queryByText("T3")).toBeNull();
  expect(screen.getByText("T2")).toBeTruthy();
  expect(banner()).toBeNull();
  expect(
    vi
      .mocked(invoke)
      .mock.calls.filter(([c]) => c === "remove_playlist_entries")
      .map(([, x]) => x),
  ).toEqual([
    {
      playlistId: "p",
      entries: [
        {
          trackId: 1,
          itemId: "entry-1",
          itemType: undefined,
          index: undefined,
          addedAt: undefined,
        },
        {
          trackId: 3,
          itemId: "entry-3",
          itemType: undefined,
          index: undefined,
          addedAt: undefined,
        },
      ],
    },
  ]);
  expect(await screen.findByText("Removed 2 songs")).toBeTruthy();
  // Its own write: no reload.
  expect(api.getPlaylistTracksPage).toHaveBeenCalledTimes(1);
});

it("a remove where only some landed says how many", async () => {
  const quiet = vi.spyOn(console, "error").mockImplementation(() => {});
  try {
    mockInvoke({
      remove_playlist_entries: () => ({
        removed: [{ trackId: 1, itemType: null, addedAt: null, index: 0 }],
        skipped: 0,
        error: { status: 500, body: "x" },
      }),
      get_playlist_folders: () => ({
        items: [],
        totalNumberOfItems: 0,
        cursor: null,
      }),
    });
    const { nav } = await openPlaylist();
    selectFromMenu(nav, "T1");
    fireEvent.click(rowButton("T2"));
    menuForElement(rowButton("T2"))!();
    const extra = vi.mocked(nav.tracksMenu).mock.lastCall![1]!;
    const confirm = (await item(extra, "Remove from this playlist")!
      .submenu!()) as TvMenuSpec;
    api.getPlaylistTracksPage.mockResolvedValue({
      items: [b, c],
      totalNumberOfItems: 2,
    });
    await act(async () => {
      await item(confirm, "Remove")!.onSelect!();
    });
    expect(await screen.findByText("Removed 1 of 2 songs")).toBeTruthy();
    // The rows come back from the server.
    expect(await screen.findByText("T2")).toBeTruthy();
    expect(screen.queryByText("T1")).toBeNull();
  } finally {
    quiet.mockRestore();
  }
});

it("a selected row shows a tick in place of its number", async () => {
  const { nav } = await openPlaylist();
  selectFromMenu(nav, "T2");
  const row = rowFor("T2");
  expect(row.hasAttribute("data-selected")).toBe(true);
  expect(within(row).queryByText("2")).toBeNull();
  expect(rowFor("T1").hasAttribute("data-selected")).toBe(false);
});

it("a song that can't be played offers no Select and can't be ticked", async () => {
  api.getPlaylistTracksPage.mockResolvedValue({
    items: [
      a,
      mkTrack(2, { streamReady: false }),
      mkTrack(3, { explicit: true }),
    ],
    totalNumberOfItems: 3,
  });
  const store = signedIn(42);
  store.set(allowExplicitAtom, false);
  const { nav } = renderTv(
    <TvTrackListScreen view={{ type: "playlist", uuid: "p" }} />,
    { store },
  );
  await screen.findByText("T3");
  fireEvent.click(rowMore("T2"));
  expect(
    vi.mocked(nav.trackMenu).mock.lastCall![1]!.map((i) => i.label),
  ).toEqual(["Move", "Remove from this playlist"]);
  selectFromMenu(nav, "T1");
  fireEvent.click(rowButton("T2"));
  fireEvent.click(rowButton("T3"));
  expect(isTicked("T2")).toBe(false);
  expect(isTicked("T3")).toBe(false);
  expect(banner()!.textContent).toBe("1 selected");
  // A blocked row still opens the selection's actions.
  menuForElement(rowButton("T3"))!();
  expect(vi.mocked(nav.tracksMenu).mock.lastCall![0]).toEqual([a]);
});

it("a remove where some were already gone says how many went", async () => {
  mockInvoke({
    remove_playlist_entries: () => ({
      removed: [{ trackId: 1, itemType: null, addedAt: null, index: 0 }],
      skipped: 1,
      error: null,
    }),
    get_playlist_folders: () => ({
      items: [],
      totalNumberOfItems: 0,
      cursor: null,
    }),
  });
  const { nav } = await openPlaylist();
  selectFromMenu(nav, "T1");
  fireEvent.click(rowButton("T2"));
  menuForElement(rowButton("T2"))!();
  const extra = vi.mocked(nav.tracksMenu).mock.lastCall![1]!;
  const confirm = (await item(extra, "Remove from this playlist")!
    .submenu!()) as TvMenuSpec;
  await act(async () => {
    await item(confirm, "Remove")!.onSelect!();
  });
  expect(await screen.findByText("Removed 1 of 2 songs")).toBeTruthy();
  expect(screen.queryByText("T1")).toBeNull();
  expect(screen.queryByText("T2")).toBeNull();
  // Not a failure: no reload.
  expect(api.getPlaylistTracksPage).toHaveBeenCalledTimes(1);
});

it("leaving the screen ends selecting", async () => {
  const { nav, rerender } = await openPlaylist();
  selectFromMenu(nav, "T1");
  const view = (active: boolean) => (
    <Shown active={active}>
      <TvTrackListScreen view={{ type: "playlist", uuid: "p" }} />
    </Shown>
  );
  rerender(view(false));
  rerender(view(true));
  expect(banner()).toBeNull();
  expect(isTicked("T1")).toBe(false);
});
