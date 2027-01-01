import { act, renderHook } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import { Provider, createStore } from "jotai";
import type { PropsWithChildren } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  addTrackToFavoritesCache,
  removeTrackFromFavoritesCache,
} from "../api/tidal";
import { authTokensAtom } from "../atoms/auth";
import { favoriteTrackIdsAtom } from "../atoms/favorites";
import type { Track } from "../types";
import { useFavorites } from "./useFavorites";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => Promise.resolve(undefined)),
}));
vi.mock("../api/tidal", async (original) => ({
  ...(await original<typeof import("../api/tidal")>()),
  addTrackToFavoritesCache: vi.fn(),
  removeTrackFromFavoritesCache: vi.fn(),
}));

const LOCAL = 2 ** 52;
const track = (id: number): Track => ({ id, title: "t", duration: 1 });

function setup(favorites: number[]) {
  const store = createStore();
  store.set(authTokensAtom, {
    access_token: "a",
    refresh_token: "r",
    expires_in: 1,
    token_type: "Bearer",
    user_id: 1,
  });
  store.set(favoriteTrackIdsAtom, new Set(favorites));
  const wrapper = ({ children }: PropsWithChildren) => (
    <Provider store={store}>{children}</Provider>
  );
  const { result } = renderHook(() => useFavorites(), { wrapper });
  return { store, result };
}

beforeEach(() => vi.clearAllMocks());

describe("useFavorites with a local song", () => {
  it("adds and removes nothing", async () => {
    const { store, result } = setup([1]);
    const before = store.get(favoriteTrackIdsAtom);
    await act(async () => {
      await result.current.addFavoriteTrack(LOCAL, track(LOCAL));
      await result.current.removeFavoriteTrack(LOCAL);
    });
    expect(store.get(favoriteTrackIdsAtom)).toBe(before);
    expect(addTrackToFavoritesCache).not.toHaveBeenCalled();
    expect(removeTrackFromFavoritesCache).not.toHaveBeenCalled();
    expect(invoke).not.toHaveBeenCalled();
  });

  it("still adds and removes an online track", async () => {
    const { store, result } = setup([1]);
    await act(() => result.current.addFavoriteTrack(2, track(2)));
    expect([...store.get(favoriteTrackIdsAtom)]).toEqual([1, 2]);
    await act(() => result.current.removeFavoriteTrack(1));
    expect([...store.get(favoriteTrackIdsAtom)]).toEqual([2]);
    expect(invoke).toHaveBeenCalledTimes(2);
  });
});
