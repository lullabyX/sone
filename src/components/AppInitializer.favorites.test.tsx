import type { PropsWithChildren } from "react";
import { afterEach, expect, it, vi } from "vitest";
import { act, cleanup, renderHook } from "@testing-library/react";
import { Provider, createStore } from "jotai";
import { invoke } from "@tauri-apps/api/core";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => Promise.resolve(undefined)),
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(() => Promise.resolve(() => {})),
}));
vi.mock("@tauri-apps/api/window", () => {
  const noop = () => Promise.resolve(() => {});
  const win = {
    setFullscreen: vi.fn(() => Promise.resolve()),
    isFullscreen: vi.fn(() => Promise.resolve(false)),
    onCloseRequested: vi.fn(noop),
    listen: vi.fn(noop),
    onFocusChanged: vi.fn(noop),
    onResized: vi.fn(noop),
  };
  return { getCurrentWindow: () => win };
});
vi.mock("@tauri-apps/plugin-deep-link", () => ({
  getCurrent: vi.fn(() => Promise.resolve(null)),
  onOpenUrl: vi.fn(() => Promise.resolve(() => {})),
}));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: vi.fn() }));
vi.mock("../hooks/useOverlayBridge", () => ({ useOverlayBridge: () => {} }));
vi.mock("../hooks/useMcpBridge", () => ({ useMcpBridge: () => {} }));

import { AppInitializer } from "./AppInitializer";
import { ToastProvider } from "../contexts/ToastContext";
import { authTokensAtom, isAuthenticatedAtom } from "../atoms/auth";
import {
  favoriteAlbumIdsAtom,
  favoriteMixIdsAtom,
  favoritePlaylistUuidsAtom,
  favoriteTrackIdsAtom,
  favoriteVideoIdsAtom,
  followedArtistIdsAtom,
} from "../atoms/favorites";
import { saveForLaterKeysAtom } from "../atoms/saveForLater";
import { useFavorites } from "../hooks/useFavorites";
import { useSaveForLater } from "../hooks/useSaveForLater";
import type { SaveForLaterRef } from "../lib/saveForLater";

afterEach(() => {
  cleanup();
  localStorage.clear();
});

const LOOKUPS = [
  "get_all_favorite_ids",
  "get_favorite_mix_ids",
  "get_save_for_later_ids",
  "get_favorite_video_ids",
];

/** Signs in against a server that already likes track 1 and answers one
 *  request at a time, in order, each when `answer` says so. With `besideQueue`
 *  the lookups don't wait for each other or for edits. */
async function launch({
  besideQueue = false,
  savedItems = [] as SaveForLaterRef[],
  failing = "",
} = {}) {
  const saved = new Set([1]);
  const release: Record<string, (() => void)[]> = {};
  let tail: Promise<unknown> = Promise.resolve();
  const send = async (cmd: string, run: () => unknown) => {
    await new Promise<void>((r) => (release[cmd] ??= []).push(r));
    if (cmd === failing) throw new Error("offline");
    return run();
  };
  const queued = (cmd: string, run: () => unknown) =>
    besideQueue && LOOKUPS.includes(cmd)
      ? send(cmd, run)
      : (tail = tail.catch(() => {}).then(() => send(cmd, run)));
  vi.mocked(invoke).mockImplementation(((
    cmd: string,
    args: { trackId: number },
  ) => {
    if (cmd === "get_all_favorite_ids")
      return queued(cmd, () => ({
        tracks: [...saved],
        albums: [],
        artists: [],
        playlists: [],
      }));
    if (cmd === "get_save_for_later_ids") return queued(cmd, () => savedItems);
    if (LOOKUPS.includes(cmd)) return queued(cmd, () => []);
    if (cmd === "add_favorite_track")
      return queued(cmd, () => void saved.add(args.trackId));
    if (cmd === "remove_favorite_track")
      return queued(cmd, () => void saved.delete(args.trackId));
    if (/^(add|remove)_/.test(cmd)) return queued(cmd, () => undefined);
    if (cmd === "load_saved_auth") return new Promise(() => {});
    if (cmd === "get_feed")
      return Promise.resolve({ items: [], unseenCount: 0 });
    return Promise.resolve(undefined);
  }) as never);

  const store = createStore();
  store.set(authTokensAtom, { access_token: "t", user_id: 7 } as never);
  store.set(isAuthenticatedAtom, true);
  const { result } = renderHook(
    () => ({ favorites: useFavorites(), later: useSaveForLater() }),
    {
      wrapper: ({ children }: PropsWithChildren) => (
        <Provider store={store}>
          <ToastProvider>
            <AppInitializer />
            {children}
          </ToastProvider>
        </Provider>
      ),
    },
  );
  await act(async () => {});
  const answer = async (...cmds: string[]) => {
    for (const cmd of cmds) {
      await vi.waitFor(() => expect(release[cmd]?.length).toBeTruthy());
      await act(async () => {
        release[cmd].shift()!();
        await new Promise((r) => setTimeout(r, 0));
      });
    }
  };
  return {
    store,
    saved,
    answer,
    favorites: () => result.current.favorites,
    later: () => result.current.later,
  };
}

it("a track liked while the hearts load stays liked", async () => {
  const { store, saved, answer, favorites } = await launch();
  act(() => void favorites().addFavoriteTrack(5));
  await answer(...LOOKUPS);
  expect(store.get(favoriteTrackIdsAtom)).toEqual(new Set([1, 5]));
  await answer("add_favorite_track");
  expect(store.get(favoriteTrackIdsAtom)).toEqual(saved);
});

it("a liked track, shown unliked until the hearts load, can be unliked", async () => {
  const { store, saved, answer, favorites } = await launch();
  act(() => void favorites().addFavoriteTrack(1));
  act(() => void favorites().removeFavoriteTrack(1));
  await answer(...LOOKUPS);
  expect(store.get(favoriteTrackIdsAtom).has(1)).toBe(false);
  await answer("add_favorite_track", "remove_favorite_track");
  expect(store.get(favoriteTrackIdsAtom)).toEqual(saved);
});

type Favorites = ReturnType<typeof useFavorites>;
it.each([
  ["album", (f: Favorites) => f.addFavoriteAlbum(5), favoriteAlbumIdsAtom, 5],
  ["artist", (f: Favorites) => f.followArtist(5), followedArtistIdsAtom, 5],
  [
    "playlist",
    (f: Favorites) => f.addFavoritePlaylist("p"),
    favoritePlaylistUuidsAtom,
    "p",
  ],
  ["mix", (f: Favorites) => f.addFavoriteMix("m"), favoriteMixIdsAtom, "m"],
  ["video", (f: Favorites) => f.addFavoriteVideo(5), favoriteVideoIdsAtom, 5],
] as const)(
  "a %s added while the hearts load stays added",
  async (_kind, add, target, id) => {
    const { store, answer, favorites } = await launch();
    act(() => void add(favorites()));
    await answer(...LOOKUPS);
    expect([...store.get(target as typeof favoriteTrackIdsAtom)]).toEqual([id]);
  },
);

it("an item saved for later while the saved items load stays saved", async () => {
  const { store, answer, later } = await launch();
  act(() => void later().save({ type: "albums", id: "5" }));
  await answer(...LOOKUPS, "add_to_save_for_later");
  expect(store.get(saveForLaterKeysAtom)).toEqual(new Set(["albums:5"]));
});

const album5 = { type: "albums" as const, id: "5" };

it("an item saved before the saved items arrive stays saved", async () => {
  const { store, answer, later } = await launch({ besideQueue: true });
  act(() => void later().save(album5));
  await answer("add_to_save_for_later", "get_save_for_later_ids");
  expect(store.get(saveForLaterKeysAtom)).toEqual(new Set(["albums:5"]));
});

it("an item removed before the saved items arrive stays removed", async () => {
  const { store, answer, later } = await launch({
    besideQueue: true,
    savedItems: [album5],
  });
  act(() => void later().unsave(album5));
  await answer("remove_from_save_for_later", "get_save_for_later_ids");
  expect(store.get(saveForLaterKeysAtom)).toEqual(new Set());
});

it.each([
  ["before", ["add_to_save_for_later", "get_save_for_later_ids"]],
  ["after", ["get_save_for_later_ids", "add_to_save_for_later"]],
])(
  "a save that fails %s the saved items arrive isn't kept",
  async (_when, order) => {
    const { store, answer, later } = await launch({
      besideQueue: true,
      failing: "add_to_save_for_later",
    });
    act(
      () =>
        void later()
          .save(album5)
          .catch(() => {}),
    );
    await answer(...order);
    expect(store.get(saveForLaterKeysAtom)).toEqual(new Set());
  },
);

it("a failed save of an item that was already saved leaves it saved", async () => {
  const { store, answer, later } = await launch({
    besideQueue: true,
    savedItems: [album5],
    failing: "add_to_save_for_later",
  });
  act(
    () =>
      void later()
        .save(album5)
        .catch(() => {}),
  );
  await answer("get_save_for_later_ids", "add_to_save_for_later");
  expect(store.get(saveForLaterKeysAtom)).toEqual(new Set(["albums:5"]));
});

it("hearts that arrive after signing out are ignored", async () => {
  const { store, answer } = await launch();
  await act(async () => store.set(isAuthenticatedAtom, false));
  await answer(...LOOKUPS);
  expect(store.get(favoriteTrackIdsAtom).size).toBe(0);
});
