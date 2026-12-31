import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { createStore } from "jotai";
import { invoke } from "@tauri-apps/api/core";
import { localDeletionAtom } from "../atoms/local";
import {
  currentTrackAtom,
  historyAtom,
  isPlayingAtom,
  playbackSourceAtom,
  queueAtom,
} from "../atoms/playback";
import type { Track } from "../types";
import { deferred } from "../components/tv/tvTestUtils";
import { deleteLocalMusic } from "./deleteLocalMusic";
import { localSong } from "./localLibrary.fixture";
import { PLAYBACK_STATE_KEY } from "./localPlayback";
import { markPlaybackLoading } from "./playbackPosition";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

const online: Track = { id: 7, title: "Online", duration: 100 };
const answers: Record<string, () => Promise<unknown>> = {};

const calls = () =>
  vi
    .mocked(invoke)
    .mock.calls.filter(
      ([cmd]) =>
        cmd !== "get_playback_position" && cmd !== "get_gapless_supported",
    );
const commands = () => calls().map(([cmd]) => cmd);
const args = (cmd: string) =>
  calls()
    .filter(([c]) => c === cmd)
    .map(([, a]) => a as Record<string, unknown>);

function playing(current: Track | null, queue: Track[]) {
  const store = createStore();
  store.set(currentTrackAtom, current);
  store.set(isPlayingAtom, current !== null);
  store.set(queueAtom, queue);
  store.set(historyAtom, [localSong(3), online]);
  return store;
}

beforeEach(() => {
  for (const cmd of Object.keys(answers)) delete answers[cmd];
  vi.mocked(invoke).mockReset();
  vi.mocked(invoke).mockImplementation(
    (cmd) => answers[cmd]?.() ?? Promise.resolve(undefined),
  );
  vi.spyOn(console, "error").mockImplementation(() => {});
});
afterEach(() => {
  markPlaybackLoading(false);
  vi.restoreAllMocks();
  vi.useRealTimers();
  localStorage.clear();
});

it("cleans playback, then saves and publishes that, then deletes", async () => {
  const store = playing(localSong(1), [localSong(2), online]);
  const saving = deferred();
  answers.save_playback_queue = () => saving.promise;

  const deleting = deleteLocalMusic(store);
  await vi.waitFor(() => expect(commands()).toContain("save_playback_queue"));
  expect(store.get(localDeletionAtom)).toBe("running");
  expect(commands()).not.toContain("delete_local_data");
  saving.resolve();

  expect(await deleting).toBe(true);
  expect(store.get(localDeletionAtom)).toBeNull();
  expect(commands()).toEqual([
    "stop_track",
    "clear_next_track",
    "save_playback_queue",
    "mcp_publish_state",
    "delete_local_data",
  ]);
  const saved = args("save_playback_queue")[0].snapshotJson as string;
  expect(JSON.parse(saved)).toMatchObject({
    currentTrack: null,
    queue: [online],
    history: [online],
  });
  expect(localStorage.getItem(PLAYBACK_STATE_KEY)).toBe(saved);
  expect(args("mcp_publish_state")).toMatchObject([
    { nowPlaying: null, queue: [{ id: 7 }] },
  ]);
});

it("lets an online song play on", async () => {
  const store = playing(online, [localSong(2)]);
  await deleteLocalMusic(store);
  expect(store.get(currentTrackAtom)).toBe(online);
  expect(store.get(isPlayingAtom)).toBe(true);
  expect(commands()).not.toContain("stop_track");
  expect(args("mcp_publish_state")).toMatchObject([
    { nowPlaying: { trackId: 7, isPlaying: true }, queue: [] },
  ]);
});

it.each(["save_playback_queue", "mcp_publish_state"])(
  "deletes even when %s fails",
  async (cmd) => {
    answers[cmd] = () => Promise.reject(new Error("disk full"));
    const store = playing(null, [localSong(2)]);
    expect(await deleteLocalMusic(store)).toBe(true);
    expect(commands()).toContain("delete_local_data");
  },
);

it("remembers that something could not be deleted, until it could", async () => {
  answers.delete_local_data = () => Promise.reject({ kind: "Io" });
  const store = playing(null, []);
  expect(await deleteLocalMusic(store)).toBe(false);
  expect(store.get(localDeletionAtom)).toBe("failed");

  delete answers.delete_local_data;
  expect(await deleteLocalMusic(store)).toBe(true);
  expect(store.get(localDeletionAtom)).toBeNull();
});

it.each([true, false])(
  "cleans, saves and publishes again when a song came back meanwhile (deleted: %s)",
  async (works) => {
    const store = playing(null, [online]);
    answers.delete_local_data = () => {
      store.set(currentTrackAtom, localSong(4));
      store.set(historyAtom, [localSong(5)]);
      return works ? Promise.resolve() : Promise.reject("busy");
    };
    expect(await deleteLocalMusic(store)).toBe(works);
    expect(store.get(currentTrackAtom)).toBeNull();
    expect(store.get(historyAtom)).toEqual([]);
    const after = commands().slice(commands().indexOf("delete_local_data"));
    expect(after).toEqual([
      "delete_local_data",
      "stop_track",
      "clear_next_track",
      "save_playback_queue",
      "mcp_publish_state",
    ]);
    const last = args("save_playback_queue")[1].snapshotJson as string;
    expect(JSON.parse(last)).toMatchObject({ currentTrack: null, history: [] });
    expect(localStorage.getItem(PLAYBACK_STATE_KEY)).toBe(last);
  },
);

it("cleans again when only a local source came back", async () => {
  const store = playing(online, []);
  answers.delete_local_data = async () => {
    store.set(playbackSourceAtom, {
      type: "local",
      id: "local",
      name: "Local",
      tracks: [],
    });
  };
  await deleteLocalMusic(store);
  expect(store.get(playbackSourceAtom)).toBeNull();
  expect(args("save_playback_queue")).toHaveLength(2);
});

it("ends as failed when something unexpected throws", async () => {
  const broken = {
    ...online,
    toJSON: () => {
      throw new Error("broken");
    },
  };
  const store = playing(null, [broken]);
  expect(await deleteLocalMusic(store)).toBe(false);
  expect(store.get(localDeletionAtom)).toBe("failed");
});

it("waits for a play that is still starting", async () => {
  vi.useFakeTimers();
  const store = playing(localSong(1), []);
  markPlaybackLoading(true);
  const deleting = deleteLocalMusic(store);
  await vi.advanceTimersByTimeAsync(500);
  expect(commands()).toEqual([]);
  expect(store.get(currentTrackAtom)).not.toBeNull();

  markPlaybackLoading(false);
  await vi.advanceTimersByTimeAsync(100);
  expect(await deleting).toBe(true);
  expect(store.get(currentTrackAtom)).toBeNull();
});

it("doesn't wait forever for it", async () => {
  vi.useFakeTimers();
  const store = playing(localSong(1), []);
  markPlaybackLoading(true);
  const deleting = deleteLocalMusic(store);
  await vi.advanceTimersByTimeAsync(20_000);
  expect(await deleting).toBe(true);
  expect(commands()).toContain("delete_local_data");
});
