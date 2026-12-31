import { beforeEach, describe, expect, it, vi } from "vitest";
import { createStore } from "jotai";
import { invoke } from "@tauri-apps/api/core";
import {
  buildPlaybackSnapshot,
  followLocalLibrary,
  hasLocalInPlayback,
  rehydrateSnapshot,
  removeLocalFromPlayback,
  slimForPersistence,
} from "./localPlayback";
import { localLibrary, localSong } from "./localLibrary.fixture";
import {
  clearResumePoint,
  currentResumePoint,
  setResumePoint,
} from "./playbackPosition";
import {
  contextSourceAtom,
  currentTrackAtom,
  historyAtom,
  isPlayingAtom,
  manualQueueAtom,
  originalQueueAtom,
  playbackSourceAtom,
  queueAtom,
  streamInfoAtom,
} from "../atoms/playback";
import { currentVideoAtom } from "../atoms/video";
import { GAPLESS_REARM_EVENT } from "../hooks/useGaplessPrefetch";
import type { PlaybackSource, QueuedTrack, Track } from "../types";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => Promise.resolve()),
}));

const online = (id: number, over: object = {}) =>
  ({
    id,
    title: `T${id}`,
    duration: 100,
    _qid: `q${id}`,
    ...over,
  }) as QueuedTrack;
const local = (n: number, over: object = {}) =>
  localSong(n, { _qid: `q90${n}`, ...over }) as QueuedTrack;
const saved = (n: number, over: object = {}) => ({
  id: localSong(n).id,
  title: "",
  duration: 0,
  _qid: `q90${n}`,
  ...over,
});
const album = { type: "album", id: 5, name: "Online album" };
const localPage = { type: "local", id: "local", name: "Local" };
const source = (
  meta: Omit<PlaybackSource, "tracks">,
  tracks: Track[],
): PlaybackSource => ({ ...meta, tracks: tracks as QueuedTrack[] });

const commands = () => vi.mocked(invoke).mock.calls.map(([cmd]) => cmd);
const lookups = () =>
  vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === "get_local_tracks");

/** The library knows these songs. */
const index = (...songs: Track[]) =>
  vi.mocked(invoke).mockImplementation((_cmd, args) => {
    const { trackIds } = args as { trackIds: number[] };
    return Promise.resolve(
      trackIds.flatMap((id) => songs.find((s) => s.id === id) ?? []),
    );
  });

const rehydrated = async (snapshot: object) =>
  JSON.parse(await rehydrateSnapshot(JSON.stringify(snapshot)));

beforeEach(() => {
  vi.mocked(invoke).mockReset();
  vi.mocked(invoke).mockImplementation(() => Promise.resolve());
  clearResumePoint();
});

describe("slimForPersistence", () => {
  it("keeps only what finds a local song again and its place in the queue", () => {
    const slim = slimForPersistence(local(1, { _source: localPage }));
    expect(slim).toStrictEqual(saved(1, { _source: localPage }));
  });

  it("leaves an online track alone", () => {
    const track = online(1);
    expect(slimForPersistence(track)).toBe(track);
  });
});

describe("buildPlaybackSnapshot", () => {
  it("saves local songs by id everywhere", () => {
    const store = createStore();
    const mixed = [online(1), local(1)];
    const slim = [online(1), saved(1)];
    store.set(currentTrackAtom, local(2));
    store.set(queueAtom, mixed);
    store.set(manualQueueAtom, mixed);
    store.set(historyAtom, mixed);
    store.set(originalQueueAtom, mixed);
    store.set(playbackSourceAtom, source(localPage, [local(1)]));
    store.set(contextSourceAtom, source(localPage, [local(2)]));
    expect(JSON.parse(buildPlaybackSnapshot(store))).toEqual({
      currentTrack: saved(2),
      queue: slim,
      history: slim,
      manualQueue: slim,
      originalQueue: slim,
      playbackSource: { ...localPage, tracks: [saved(1)] },
      contextSource: { ...localPage, tracks: [saved(2)] },
    });
  });

  it("writes the same text as ever without local songs", () => {
    const store = createStore();
    const from = source(album, [online(1)]);
    const played = online(1, { _playingFrom: from, _contextFrom: null });
    store.set(currentTrackAtom, played);
    store.set(queueAtom, [online(2)]);
    store.set(
      historyAtom,
      Array.from({ length: 501 }, (_, i) => online(i + 10)),
    );
    store.set(manualQueueAtom, [online(3, { _source: album })]);
    store.set(playbackSourceAtom, from);
    expect(buildPlaybackSnapshot(store)).toBe(
      JSON.stringify({
        currentTrack: online(1),
        queue: [online(2)],
        history: Array.from({ length: 500 }, (_, i) => online(i + 11)),
        manualQueue: [online(3, { _source: album })],
        originalQueue: null,
        playbackSource: from,
        contextSource: null,
      }),
    );
    expect(store.get(currentTrackAtom)).toHaveProperty("_playingFrom", from);
  });
});

describe("rehydrateSnapshot", () => {
  it("fills in known songs and drops unknown ones, in one call", async () => {
    const unplugged = localSong(2, { streamReady: false });
    index(localSong(1), unplugged);
    const tracks = [saved(1), online(1), saved(3), saved(2), online(2)];
    const full = [
      local(1),
      online(1),
      { ...unplugged, _qid: "q902" },
      online(2),
    ];
    const result = await rehydrated({
      currentTrack: saved(1, { _source: localPage }),
      queue: tracks,
      manualQueue: tracks,
      history: tracks,
      originalQueue: tracks,
      playbackSource: source(localPage, tracks as Track[]),
      contextSource: source(album, tracks as Track[]),
    });
    expect(result).toEqual({
      currentTrack: local(1, { _source: localPage }),
      queue: full,
      manualQueue: full,
      history: full,
      originalQueue: full,
      playbackSource: { ...localPage, tracks: full },
      contextSource: { ...album, tracks: full },
    });
    expect(lookups()).toEqual([
      [
        "get_local_tracks",
        { trackIds: [localSong(1).id, localSong(3).id, localSong(2).id] },
      ],
    ]);
  });

  it("drops a playing song and a local source that are gone", async () => {
    index();
    const albumSource = {
      type: "local-album",
      id: localSong(1000).id,
      name: "Slow Ferry",
    };
    const result = await rehydrated({
      currentTrack: saved(1),
      queue: [online(1)],
      playbackSource: source(localPage, [saved(1)] as Track[]),
      contextSource: source(albumSource, [saved(2)] as Track[]),
    });
    expect(result).toEqual({
      currentTrack: null,
      queue: [online(1)],
      playbackSource: null,
      contextSource: null,
    });
  });

  it("keeps the source of a song that was queued on its own", async () => {
    index(localSong(1));
    const result = await rehydrated({
      currentTrack: saved(1),
      playbackSource: source(localPage, []),
    });
    expect(result.playbackSource).toEqual({ ...localPage, tracks: [] });
  });

  it("asks for nothing and changes nothing without local songs", async () => {
    const raw = JSON.stringify({ currentTrack: online(1), queue: [online(2)] });
    expect(await rehydrateSnapshot(raw)).toBe(raw);
    expect(await rehydrateSnapshot("null")).toBe("null");
    expect(invoke).not.toHaveBeenCalled();
  });

  it("restores the online tracks when the library can't answer", async () => {
    vi.spyOn(console, "error").mockImplementationOnce(() => {});
    vi.mocked(invoke).mockRejectedValue("broken");
    const result = await rehydrated({
      currentTrack: saved(1),
      queue: [saved(1), online(1)],
      playbackSource: source(album, [online(1)]),
    });
    expect(result).toEqual({
      currentTrack: null,
      queue: [online(1)],
      playbackSource: { ...album, tracks: [online(1)] },
    });
  });

  it("reads a snapshot with full local songs", async () => {
    index(localSong(1, { title: "Retagged" }));
    const result = await rehydrated({
      currentTrack: local(1),
      queue: [local(1)],
    });
    expect(result.queue).toEqual([local(1, { title: "Retagged" })]);
    expect(result.currentTrack.title).toBe("Retagged");
  });

  it("copes with a half broken snapshot", async () => {
    index(localSong(1));
    const result = await rehydrated({
      currentTrack: 7,
      queue: [null, "x", { id: String(localSong(2).id) }, saved(1)],
      history: {},
      playbackSource: { type: "local" },
    });
    expect(result.queue).toContainEqual(local(1));
    expect(lookups()[0][1]).toEqual({ trackIds: [localSong(1).id] });
    await expect(rehydrateSnapshot("{")).rejects.toThrow();
  });
});

describe("followLocalLibrary", () => {
  const LISTS = [queueAtom, manualQueueAtom, historyAtom, originalQueueAtom];
  const away = (n: number, over: object = {}) =>
    local(n, { streamReady: false, ...over });
  const fill = (tracks: QueuedTrack[], current = tracks[0]) => {
    const store = createStore();
    for (const list of LISTS) store.set(list as typeof queueAtom, tracks);
    store.set(currentTrackAtom, { ...current });
    store.set(
      playbackSourceAtom,
      source(
        localPage,
        tracks.map((t) => ({ ...t })),
      ),
    );
    store.set(
      contextSourceAtom,
      source(
        album,
        tracks.map((t) => ({ ...t })),
      ),
    );
    return store;
  };
  /** Counts the writes others would see. */
  const watch = (store: ReturnType<typeof createStore>) => {
    const written = vi.fn();
    for (const atom of [
      ...LISTS,
      currentTrackAtom,
      playbackSourceAtom,
      contextSourceAtom,
    ])
      store.sub(atom, written);
    return written;
  };
  const expectAll = (
    store: ReturnType<typeof createStore>,
    tracks: QueuedTrack[],
  ) => {
    for (const list of LISTS) expect(store.get(list)).toEqual(tracks);
    expect(store.get(currentTrackAtom)).toEqual(tracks[0]);
    expect(store.get(playbackSourceAtom)?.tracks).toEqual(tracks);
    expect(store.get(contextSourceAtom)?.tracks).toEqual(tracks);
  };

  it("brings songs back when their drive does", async () => {
    const grey = online(1, { streamReady: false });
    const store = fill([away(1, { _source: localPage }), grey, away(2)]);
    await followLocalLibrary(store, localLibrary());
    expectAll(store, [local(1, { _source: localPage }), grey, local(2)]);
    expect(store.get(queueAtom)[1]).toBe(grey);
    expect(invoke).not.toHaveBeenCalled();
  });

  it("greys out songs whose drive is gone, but not unknown ones", async () => {
    index(localSong(1, { streamReady: false }));
    const store = fill([local(1), online(1), local(2), local(3)]);
    await followLocalLibrary(store, localLibrary({ songs: [localSong(2)] }));
    expectAll(store, [away(1), online(1), local(2), local(3)]);
    expect(lookups()).toEqual([
      ["get_local_tracks", { trackIds: [localSong(1).id, localSong(3).id] }],
    ]);
  });

  it("writes nothing when nothing changed, and never the playing track", async () => {
    const same = fill([local(1), online(1), away(3)]);
    const written = watch(same);
    await followLocalLibrary(same, localLibrary());
    expect(written).not.toHaveBeenCalled();
    expect(invoke).not.toHaveBeenCalled();

    const store = createStore();
    store.set(currentTrackAtom, away(1));
    const moved = watch(store);
    await followLocalLibrary(store, localLibrary());
    expect(store.get(currentTrackAtom)).toEqual(local(1));
    expect(moved).not.toHaveBeenCalled();
  });

  it("reaches the sources that Previous goes back to", async () => {
    const store = createStore();
    const from = source(localPage, [away(1)]);
    store.set(historyAtom, [online(1, { _playingFrom: from })]);
    await followLocalLibrary(store, localLibrary());
    expect(from.tracks).toEqual([local(1)]);
  });

  it("changes nothing when the library can't answer", async () => {
    vi.spyOn(console, "error").mockImplementationOnce(() => {});
    vi.mocked(invoke).mockRejectedValue("broken");
    const store = fill([local(3), away(1)]);
    await followLocalLibrary(store, localLibrary());
    expectAll(store, [local(3), local(1)]);
  });
});

describe("removeLocalFromPlayback", () => {
  it("stops a local song and leaves the online ones in order", async () => {
    const store = createStore();
    const mixed = [local(1), online(1), local(2), online(2)];
    const kept = [online(1), online(2)];
    store.set(currentTrackAtom, local(3));
    store.set(isPlayingAtom, true);
    store.set(streamInfoAtom, {} as never);
    store.set(queueAtom, mixed);
    store.set(manualQueueAtom, mixed);
    store.set(historyAtom, mixed);
    store.set(originalQueueAtom, mixed);
    store.set(playbackSourceAtom, source(localPage, [local(1)]));
    store.set(contextSourceAtom, source(album, [online(1)]));
    setResumePoint(local(3).id, 12);
    const rearmed = vi.fn();
    window.addEventListener(GAPLESS_REARM_EVENT, rearmed);

    await removeLocalFromPlayback(store);

    window.removeEventListener(GAPLESS_REARM_EVENT, rearmed);
    expect(store.get(currentTrackAtom)).toBeNull();
    expect(store.get(isPlayingAtom)).toBe(false);
    expect(store.get(streamInfoAtom)).toBeNull();
    expect(store.get(queueAtom)).toEqual(kept);
    expect(store.get(manualQueueAtom)).toEqual(kept);
    expect(store.get(historyAtom)).toEqual(kept);
    expect(store.get(originalQueueAtom)).toEqual(kept);
    expect(store.get(playbackSourceAtom)).toBeNull();
    expect(store.get(contextSourceAtom)).toEqual(source(album, [online(1)]));
    expect(currentResumePoint()).toBeNull();
    expect(commands()).toEqual(["stop_track", "clear_next_track"]);
    expect(rearmed).toHaveBeenCalledTimes(1);
  });

  it("lets an online song play on, without its way back to a local source", async () => {
    const store = createStore();
    const from = source(localPage, [local(1)]);
    const albumSource = source(album, [online(1)]);
    const current = online(1, {
      _playingFrom: from,
      _contextFrom: albumSource,
    });
    store.set(currentTrackAtom, current);
    store.set(isPlayingAtom, true);
    store.set(queueAtom, [online(2)]);
    store.set(manualQueueAtom, [online(3, { _source: localPage })]);
    store.set(historyAtom, [online(4, { _playingFrom: albumSource })]);
    store.set(playbackSourceAtom, from);
    setResumePoint(1, 12);
    const moved = vi.fn();
    store.sub(currentTrackAtom, moved);

    await removeLocalFromPlayback(store);

    expect(moved).not.toHaveBeenCalled();
    expect(store.get(currentTrackAtom)).toBe(current);
    expect(current).toEqual(
      online(1, { _playingFrom: null, _contextFrom: albumSource }),
    );
    expect(store.get(isPlayingAtom)).toBe(true);
    expect(store.get(manualQueueAtom)).toEqual([online(3)]);
    expect(store.get(historyAtom)).toEqual([
      online(4, { _playingFrom: albumSource }),
    ]);
    expect(store.get(playbackSourceAtom)).toBeNull();
    expect(store.get(originalQueueAtom)).toBeNull();
    expect(currentResumePoint()).toEqual({ trackId: 1, secs: 12 });
    expect(commands()).toEqual([]);
  });

  it("doesn't stop the audio under an open video, which already did", async () => {
    const store = createStore();
    store.set(currentTrackAtom, local(1));
    store.set(currentVideoAtom, { id: 9, title: "Video", duration: 60 });
    await removeLocalFromPlayback(store);
    expect(store.get(currentTrackAtom)).toBeNull();
    // Stopping would tell the media controls that the video has stopped.
    expect(commands()).toEqual(["clear_next_track"]);
  });

  it("arms another next song once the local one has left the queue", async () => {
    const store = createStore();
    store.set(currentTrackAtom, online(1));
    store.set(isPlayingAtom, true);
    store.set(queueAtom, [local(1), online(2)]);
    let queued: Track[] = [];
    const rearm = () => (queued = store.get(queueAtom));
    window.addEventListener(GAPLESS_REARM_EVENT, rearm);

    await removeLocalFromPlayback(store);

    window.removeEventListener(GAPLESS_REARM_EVENT, rearm);
    expect(queued).toEqual([online(2)]);
    expect(commands()).toEqual(["clear_next_track"]);
    expect(store.get(isPlayingAtom)).toBe(true);
  });

  it("leaves Previous no way back to a local source", async () => {
    const store = createStore();
    const from = source(localPage, [local(1)]);
    store.set(historyAtom, [
      online(1, { _playingFrom: from, _contextFrom: from }),
    ]);
    await removeLocalFromPlayback(store);
    // Null, not missing: Previous then clears the source.
    expect(store.get(historyAtom)).toStrictEqual([
      online(1, { _playingFrom: null, _contextFrom: null }),
    ]);
  });
});

describe("hasLocalInPlayback", () => {
  const from = source(localPage, []);
  const mixed = source(album, [local(1)]);

  it.each<[string, (store: ReturnType<typeof createStore>) => void]>([
    ["the playing song", (s) => s.set(currentTrackAtom, local(1))],
    ["the queue", (s) => s.set(queueAtom, [online(1), local(1)])],
    ["the manual queue", (s) => s.set(manualQueueAtom, [local(1)])],
    ["the unshuffled queue", (s) => s.set(originalQueueAtom, [local(1)])],
    ["the history", (s) => s.set(historyAtom, [local(1)])],
    ["the source", (s) => s.set(playbackSourceAtom, from)],
    ["a source's songs", (s) => s.set(playbackSourceAtom, mixed)],
    ["the context source", (s) => s.set(contextSourceAtom, from)],
    [
      "where a song was queued from",
      (s) => s.set(manualQueueAtom, [online(1, { _source: localPage })]),
    ],
    [
      "where a song was played from",
      (s) => s.set(historyAtom, [online(1, { _playingFrom: from })]),
    ],
  ])("finds it in %s, until it is removed", async (_where, put) => {
    const store = createStore();
    put(store);
    expect(hasLocalInPlayback(store)).toBe(true);
    await removeLocalFromPlayback(store);
    expect(hasLocalInPlayback(store)).toBe(false);
  });

  it("finds nothing in online playback", () => {
    const store = createStore();
    const albumSource = source(album, [online(1)]);
    store.set(currentTrackAtom, online(1, { _playingFrom: albumSource }));
    store.set(queueAtom, [online(2, { _source: album })]);
    store.set(playbackSourceAtom, albumSource);
    expect(hasLocalInPlayback(store)).toBe(false);
  });
});
