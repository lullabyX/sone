import { beforeEach, expect, it, vi } from "vitest";
import { localLibrary, localSong } from "../lib/localLibrary.fixture";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

import { getLocalLibrary, getLocalTracks } from "./local";

const unnamed = () =>
  localSong(1, { artist: { id: 0, name: "Unknown artist" } });

beforeEach(() => invoke.mockReset());

it("leaves out the backend's name for a missing artist", async () => {
  invoke.mockResolvedValue(localLibrary({ songs: [unnamed(), localSong(2)] }));
  const { songs } = await getLocalLibrary();
  expect(songs.map((song) => song.artist?.name)).toEqual([
    undefined,
    "Ada Winter",
  ]);

  invoke.mockResolvedValue([unnamed()]);
  expect((await getLocalTracks([1]))[0].artist).toBeUndefined();
  expect(invoke).toHaveBeenLastCalledWith("get_local_tracks", {
    trackIds: [1],
  });
});
