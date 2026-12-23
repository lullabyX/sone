import { beforeEach, describe, expect, it, vi } from "vitest";
import { act, renderHook } from "@testing-library/react";
import { Provider } from "jotai";
import type { ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { invalidateCache } from "../api/tidal";
import {
  __resetPlaylistEditsForTests,
  playlistRevision,
  queuePlaylistEdit,
} from "../lib/playlistEdits";
import { deferred, signedIn } from "../components/tv/tvTestUtils";
import type { Track } from "../types";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => Promise.resolve(undefined)),
}));

vi.mock("../api/tidal", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../api/tidal")>()),
  getPlaylistFolders: vi.fn(() => Promise.resolve({ items: [] })),
  invalidateCache: vi.fn(),
}));

import { PlaylistEditError, usePlaylists } from "./usePlaylists";

function setup() {
  const store = signedIn(42);
  const wrapper = ({ children }: { children: ReactNode }) => (
    <Provider store={store}>{children}</Provider>
  );
  return renderHook(() => usePlaylists(), { wrapper }).result;
}

const track = (id: number, itemUuid?: string): Track =>
  ({ id, title: `t${id}`, duration: 1, itemUuid, itemType: "track" }) as Track;

const moveCalls = () =>
  vi.mocked(invoke).mock.calls.filter(([c]) => c === "move_playlist_entries");

const invalidated = () => vi.mocked(invalidateCache).mock.calls.map(([k]) => k);

describe("movePlaylistEntries", () => {
  beforeEach(() => {
    vi.mocked(invoke).mockReset();
    vi.mocked(invoke).mockImplementation(async () => ({
      moved: 0,
      error: null,
    }));
    vi.mocked(invalidateCache).mockClear();
    __resetPlaylistEditsForTests();
  });

  it("sends the steps and their entries in order", async () => {
    const result = setup();
    await act(() =>
      result.current.movePlaylistEntries("p", [
        { tracks: [track(1, "a"), track(2, "b")], before: "x" },
        { tracks: [track(3, "c")], before: null },
      ]),
    );
    expect(moveCalls()).toEqual([
      [
        "move_playlist_entries",
        {
          playlistId: "p",
          steps: [
            {
              entries: [
                { trackId: 1, itemId: "a", itemType: "track" },
                { trackId: 2, itemId: "b", itemType: "track" },
              ],
              positionBefore: "x",
            },
            {
              entries: [{ trackId: 3, itemId: "c", itemType: "track" }],
              positionBefore: null,
            },
          ],
        },
      ],
    ]);
  });

  it("sends each entry once, where it first appears", async () => {
    const result = setup();
    await act(() =>
      result.current.movePlaylistEntries("p", [
        { tracks: [track(1, "a"), track(1, "a")], before: "x" },
        { tracks: [track(1, "a"), track(2, "b")], before: null },
        { tracks: [track(2, "b")], before: "y" },
      ]),
    );
    const [, args] = moveCalls()[0] as [string, any];
    expect(args.steps).toEqual([
      {
        entries: [{ trackId: 1, itemId: "a", itemType: "track" }],
        positionBefore: "x",
      },
      {
        entries: [{ trackId: 2, itemId: "b", itemType: "track" }],
        positionBefore: null,
      },
    ]);
  });

  it("rejects before queueing when an entry has no id", async () => {
    const result = setup();
    await expect(
      result.current.movePlaylistEntries("p", [
        { tracks: [track(1, "a"), track(2)], before: null },
      ]),
    ).rejects.toThrow("Playlist entry has no id");
    expect(playlistRevision("p")).toBe(0);
    expect(moveCalls()).toHaveLength(0);
  });

  it("bumps the revision as soon as it is called", async () => {
    const result = setup();
    const earlier = deferred();
    void queuePlaylistEdit("p", () => earlier.promise);
    expect(playlistRevision("p")).toBe(1);

    let move: Promise<void> | undefined;
    act(() => {
      move = result.current.movePlaylistEntries("p", [
        { tracks: [track(1, "a")], before: null },
      ]);
    });
    expect(playlistRevision("p")).toBe(2);
    await act(async () => {});
    expect(moveCalls()).toHaveLength(0);

    await act(async () => earlier.resolve());
    await move;
    expect(moveCalls()).toHaveLength(1);
  });

  it("rejects with the server's error and clears both caches", async () => {
    const cause = { kind: "api", message: { status: 400, body: "" } };
    vi.mocked(invoke).mockImplementation(async () => ({
      moved: 1,
      error: cause,
    }));
    const result = setup();
    let error: unknown;
    await act(async () => {
      await result.current
        .movePlaylistEntries("p", [{ tracks: [track(1, "a")], before: null }])
        .catch((e) => (error = e));
    });
    expect(error).toBeInstanceOf(PlaylistEditError);
    expect((error as PlaylistEditError).cause).toBe(cause);
    expect((error as PlaylistEditError).removed).toEqual([]);
    expect(invalidated()).toEqual(
      expect.arrayContaining(["playlist:p", "playlist-page:p"]),
    );
  });

  it("rejects when the command itself fails", async () => {
    vi.mocked(invoke).mockImplementation(async () => {
      throw "boom";
    });
    const result = setup();
    let error: unknown;
    await act(async () => {
      await result.current
        .movePlaylistEntries("p", [{ tracks: [track(1, "a")], before: null }])
        .catch((e) => (error = e));
    });
    expect(error).toBeInstanceOf(PlaylistEditError);
    expect((error as PlaylistEditError).cause).toBe("boom");
  });

  it("rejects without sending when an earlier write on the playlist failed", async () => {
    const result = setup();
    const earlier = deferred();
    const failed = queuePlaylistEdit("p", () => earlier.promise);
    failed.catch(() => {});

    let move: Promise<void> | undefined;
    act(() => {
      move = result.current.movePlaylistEntries("p", [
        { tracks: [track(1, "a")], before: null },
      ]);
    });
    let error: unknown;
    const settled = move!.catch((e) => (error = e));
    await act(async () => earlier.reject(new Error("earlier")));
    await settled;

    expect(moveCalls()).toHaveLength(0);
    expect(error).toBeInstanceOf(PlaylistEditError);
    expect((error as PlaylistEditError).cause).toBe("dropped");
    expect(invalidated()).toEqual(
      expect.arrayContaining(["playlist:p", "playlist-page:p"]),
    );
  });

  it("clears both caches after a move lands", async () => {
    const result = setup();
    await act(() =>
      result.current.movePlaylistEntries("p", [
        { tracks: [track(1, "a")], before: null },
      ]),
    );
    expect(invalidated()).toEqual(
      expect.arrayContaining(["playlist:p", "playlist-page:p"]),
    );
  });
});
