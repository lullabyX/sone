import { afterEach, beforeEach, it, expect, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { Provider, createStore } from "jotai";
import type { AlbumDetail, Paginated } from "../types";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => Promise.resolve(undefined)),
}));

vi.mock("../hooks/useAuth", () => ({
  useAuth: () => ({ authTokens: { user_id: 1 } }),
}));

vi.mock("../hooks/useNavigation", () => ({
  useNavigation: () => ({
    navigateToPlaylist: vi.fn(),
    navigateToAlbum: vi.fn(),
    navigateToArtist: vi.fn(),
    navigateToMix: vi.fn(),
    navigateToPlaylistFolder: vi.fn(),
  }),
}));

vi.mock("../hooks/useMediaPlay", () => ({
  useMediaPlay: () => vi.fn(),
}));

vi.mock("../hooks/useFavorites", () => ({
  useFavorites: () => ({
    favoriteAlbumIds: new Set(),
    addFavoriteAlbum: vi.fn(),
    removeFavoriteAlbum: vi.fn(),
    favoritePlaylistUuids: new Set(),
    addFavoritePlaylist: vi.fn(),
    removeFavoritePlaylist: vi.fn(),
    followedArtistIds: new Set(),
    followArtist: vi.fn(),
    unfollowArtist: vi.fn(),
    favoriteMixIds: new Set(),
    addFavoriteMix: vi.fn(),
    removeFavoriteMix: vi.fn(),
  }),
}));

let restore: { hasMore?: boolean } = {};
vi.mock("../hooks/useRestoreLoader", () => ({
  useRestoreLoader: (_loadMore: unknown, hasMore: boolean) => {
    restore = { hasMore };
  },
}));

vi.mock("./MediaCard", () => ({
  default: ({ item }: { item: AlbumDetail }) => (
    <div data-testid="card">{item.title}</div>
  ),
}));

vi.mock("./SortDropdown", () => ({
  default: ({
    onSortChange,
  }: {
    onSortChange: (s: { order: string; direction: string }) => void;
  }) => (
    <button onClick={() => onSortChange({ order: "NAME", direction: "ASC" })}>
      Sort by name
    </button>
  ),
}));

const TOTAL = 150;
const held: Array<() => void> = [];
const getFavoriteAlbums = vi.fn(
  (
    _userId: number,
    offset: number,
    limit: number,
    order: string,
  ): Promise<Paginated<AlbumDetail>> => {
    const items = Array.from(
      { length: Math.max(0, Math.min(limit, TOTAL - offset)) },
      (_, i) => ({ id: offset + i + 1, title: `${order} ${offset + i}` }),
    );
    const page = { items, totalNumberOfItems: TOTAL, offset, limit };
    // The old order's later pages are still on their way after the re-sort.
    if (order === "DATE" && offset > 0) {
      return new Promise((resolve) => held.push(() => resolve(page)));
    }
    return Promise.resolve(page);
  },
);

vi.mock("../api/tidal", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../api/tidal")>()),
  getFavoriteAlbums: (...args: [number, number, number, string]) =>
    getFavoriteAlbums(...args),
  getFlattenedPlaylists: vi.fn(() => Promise.resolve([])),
}));

import LibraryViewAll from "./LibraryViewAll";

class StubIntersectionObserver {
  observe() {}
  disconnect() {}
}
beforeEach(() =>
  vi.stubGlobal("IntersectionObserver", StubIntersectionObserver),
);
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  getFavoriteAlbums.mockClear();
  held.length = 0;
});

it("a re-sort while the rest is loading drops the old order's pages", async () => {
  render(
    <Provider store={createStore()}>
      <LibraryViewAll libraryType="albums" />
    </Provider>,
  );
  await waitFor(() => expect(restore.hasMore).toBe(true));
  fireEvent.focus(screen.getByPlaceholderText(/filter by title/i));
  await waitFor(() => expect(held).toHaveLength(1));

  fireEvent.click(screen.getByText("Sort by name"));
  await waitFor(() => expect(restore.hasMore).toBe(true));
  await act(async () => held.shift()!());
  fireEvent.focus(screen.getByPlaceholderText(/filter by title/i));

  await waitFor(() => expect(restore.hasMore).toBe(false));
  const titles = screen.getAllByTestId("card").map((c) => c.textContent);
  expect(titles).toHaveLength(TOTAL);
  expect(titles.every((t) => t?.startsWith("NAME"))).toBe(true);
  expect(
    getFavoriteAlbums.mock.calls
      .filter((c) => c[3] === "NAME")
      .map((c) => c[1]),
  ).toEqual([0, 50, 100]);
});
