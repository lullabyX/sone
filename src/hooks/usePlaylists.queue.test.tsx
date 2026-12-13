import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, renderHook } from "@testing-library/react";
import { Provider } from "jotai";
import type { ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import {
  __resetPlaylistEditsForTests,
  playlistRevision,
  queuePlaylistEdit,
} from "../lib/playlistEdits";
import { deferred, signedIn } from "../components/tv/tvTestUtils";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => Promise.resolve(undefined)),
}));

vi.mock("../api/tidal", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../api/tidal")>()),
  getPlaylistFolders: vi.fn(() => Promise.resolve({ items: [] })),
  invalidateCache: vi.fn(),
}));

import { usePlaylists } from "./usePlaylists";

function setup() {
  const store = signedIn(42);
  const wrapper = ({ children }: { children: ReactNode }) => (
    <Provider store={store}>{children}</Provider>
  );
  return renderHook(() => usePlaylists(), { wrapper }).result;
}

const invoked = () => vi.mocked(invoke).mock.calls.map(([c]) => c);

describe("usePlaylists writes go through the playlist's queue", () => {
  beforeEach(() => {
    vi.useFakeTimers({ toFake: ["setTimeout"] });
    vi.mocked(invoke).mockReset();
    vi.mocked(invoke).mockImplementation(async (cmd: string) =>
      cmd === "add_tracks_to_playlist" ? [5] : undefined,
    );
    __resetPlaylistEditsForTests();
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  it("an add waits for earlier writes and bumps the revision", async () => {
    const result = setup();
    const earlier = deferred();
    void queuePlaylistEdit("p", () => earlier.promise);
    expect(playlistRevision("p")).toBe(1);

    let added: Promise<number[]> | undefined;
    act(() => {
      added = result.current.addTracksToPlaylist("p", [5]);
    });
    expect(playlistRevision("p")).toBe(2);
    await act(async () => {});
    expect(invoked()).not.toContain("add_tracks_to_playlist");

    await act(async () => earlier.resolve());
    await expect(added).resolves.toEqual([5]);
    expect(invoked()).toContain("add_tracks_to_playlist");
  });

  it("a single add bumps the revision", async () => {
    const result = setup();
    await act(() => result.current.addTrackToPlaylist("p", 5));
    expect(playlistRevision("p")).toBe(1);
    expect(invoked()).toContain("add_track_to_playlist");
  });

  it("a name or visibility edit is queued but leaves the revision alone", async () => {
    const result = setup();
    const earlier = deferred();
    void queuePlaylistEdit("p", () => earlier.promise);

    let edit: Promise<unknown> | undefined;
    act(() => {
      edit = result.current.updatePlaylist("p", "New", "", "PUBLIC");
    });
    await act(async () => {});
    expect(invoked()).not.toContain("update_playlist");
    expect(playlistRevision("p")).toBe(1);

    await act(async () => earlier.resolve());
    await edit;
    expect(invoked()).toContain("update_playlist");
    expect(playlistRevision("p")).toBe(1);
  });
});
