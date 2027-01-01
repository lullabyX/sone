import { describe, it, expect, beforeEach, afterEach, vi } from "vitest";
import { renderHook, act, screen, cleanup } from "@testing-library/react";
import { Provider, createStore } from "jotai";
import { invoke } from "@tauri-apps/api/core";
import type { PropsWithChildren } from "react";
import {
  buildTrackStartedPayload,
  usePlaybackActions,
} from "./usePlaybackActions";
import { GAPLESS_REARM_EVENT } from "./useGaplessPrefetch";
import { ToastProvider } from "../contexts/ToastContext";
import {
  shuffleAtom,
  queueAtom,
  originalQueueAtom,
  historyAtom,
  currentTrackAtom,
  repeatAtom,
  playbackSourceAtom,
  contextSourceAtom,
  manualQueueAtom,
  consecutiveFailCountAtom,
  allowExplicitAtom,
  allowAiAtom,
  autoplayAtom,
  queueEpochAtom,
  bitPerfectAtom,
  exclusiveModeAtom,
  volumeAtom,
  isPlayingAtom,
  streamInfoAtom,
  userPausedAtom,
} from "../atoms/playback";
import { currentVideoAtom } from "../atoms/video";
import { tvVolumeLockedPingAtom } from "../atoms/tv";
import { getProxyBlockedReason } from "../lib/errorUtils";
import {
  setResumePoint,
  clearResumePoint,
  isPlaybackLoading,
  markPlaybackLoading,
  noteAudioError,
} from "../lib/playbackPosition";
import { deleteLocalMusic } from "../lib/deleteLocalMusic";
import { localSong } from "../lib/localLibrary.fixture";
import {
  hasLocalInPlayback,
  removeLocalFromPlayback,
} from "../lib/localPlayback";
import { resetPlaybackForContentChange } from "../lib/playbackReset";
import { stopTrack } from "../lib/stopTrack";
import { startVideoSession } from "../lib/videoSession";
import { deferred } from "../components/tv/tvTestUtils";
import type { QueuedTrack, StreamInfo, TidalVideo, Track } from "../types";

// playNext drives the audio backend through invoke(); stub it so play_tidal_track
// resolves and the repeat-all rebuild runs to completion. `playResult` lets a
// single case make play_tidal_track reject without disturbing the others.
let playResult: (args?: { trackId?: number }) => Promise<unknown> = () =>
  Promise.resolve({});
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn((cmd: string, args?: { trackId?: number }) => {
    if (cmd === "play_tidal_track") return playResult(args);
    return Promise.resolve({});
  }),
}));

const track = (over: Partial<Track> = {}): Track =>
  ({ id: 1, title: "T", duration: 100, ...over }) as unknown as Track;

const tracks = (n: number): Track[] =>
  Array.from({ length: n }, (_, i) => track({ id: i + 1, title: `T${i + 1}` }));

const ids = (ts: Track[]) => ts.map((t) => t.id);
const c = [track({ id: 10 }), track({ id: 11 }), track({ id: 12 })];
const src = (type: string, all: Track[]) => ({
  source: { type, id: "x", name: "X", allTracks: all },
});

function setup() {
  const store = createStore();
  const wrapper = ({ children }: PropsWithChildren) => (
    <Provider store={store}>
      <ToastProvider>{children}</ToastProvider>
    </Provider>
  );
  const { result } = renderHook(() => usePlaybackActions(), { wrapper });
  return { store, result };
}

describe("setShuffledQueue keys off the current global shuffle state", () => {
  // shuffleAtom/allowExplicitAtom are atomWithStorage; reset jsdom localStorage
  // so each case starts from the atom defaults (shuffle off, explicit allowed).
  beforeEach(() => {
    localStorage.clear();
  });

  it("does NOT enable global shuffle when it was off (detail-page shuffle-play)", () => {
    const { store, result } = setup();
    act(() => {
      result.current.setShuffledQueue(tracks(5));
    });
    expect(store.get(shuffleAtom)).toBe(false);
    expect(store.get(originalQueueAtom)).toBeNull();
    expect(store.get(queueAtom)).toHaveLength(5);
  });

  it("keeps global shuffle on and saves original order when it was already on", () => {
    const { store, result } = setup();
    act(() => {
      store.set(shuffleAtom, true);
      result.current.setShuffledQueue(tracks(5));
    });
    expect(store.get(shuffleAtom)).toBe(true);
    const orig = store.get(originalQueueAtom);
    expect(orig).not.toBeNull();
    expect(orig!.map((t) => t.id)).toEqual([1, 2, 3, 4, 5]);
    expect(store.get(queueAtom)).toHaveLength(5);
  });
});

describe("repeat-all loop keeps play history for source-backed playlists", () => {
  beforeEach(() => {
    localStorage.clear();
  });

  // End-of-playlist state for a 4-track [1,2,3,4] playlist: 1-3 in history, 4
  // playing, queue drained. playNext() with repeat-all then loops back.
  function atEndOfPlaylist(store: ReturnType<typeof createStore>) {
    const all = tracks(4);
    store.set(repeatAtom, 1);
    store.set(historyAtom, [all[0], all[1], all[2]]);
    store.set(currentTrackAtom, all[3]);
    store.set(queueAtom, []);
    return all;
  }

  it("preserves history (incl. the just-finished track) when looping a playlist", async () => {
    const { store, result } = setup();
    const all = atEndOfPlaylist(store);
    store.set(playbackSourceAtom, {
      type: "playlist",
      id: "p1",
      name: "P",
      tracks: all,
    } as never);

    await act(async () => {
      await result.current.playNext();
    });

    // History survived the loop, and track 4 carried over via the natural push.
    expect(store.get(historyAtom).map((t) => t.id)).toEqual([1, 2, 3, 4]);
    // Loop restarted at the first track with the rest re-queued.
    expect(store.get(currentTrackAtom)?.id).toBe(1);
    expect(store.get(queueAtom).map((t) => t.id)).toEqual([2, 3, 4]);
  });

  it("still clears history in the no-source fallback (queue rebuilt from history)", async () => {
    const { store, result } = setup();
    atEndOfPlaylist(store);
    store.set(playbackSourceAtom, null);
    store.set(contextSourceAtom, null);

    await act(async () => {
      await result.current.playNext();
    });

    // No source → the queue is rebuilt FROM history, so clearing prevents it
    // from growing on every loop.
    expect(store.get(historyAtom)).toEqual([]);
    expect(store.get(currentTrackAtom)?.id).toBe(1);
    expect(store.get(queueAtom).map((t) => t.id)).toEqual([2, 3, 4]);
  });
});

describe("a blocked proxy never enters the skip drain", () => {
  beforeEach(() => {
    localStorage.clear();
    playResult = () => Promise.resolve({});
  });

  /** As Tauri delivers it: SoneError is #[serde(tag="kind", content="message")],
   *  so ProxyBlocked's `message` is an OBJECT carrying `reason`. */
  const proxyBlocked = {
    kind: "ProxyBlocked",
    message: { reason: "proxy port must not be 0" },
  };

  it("leaves the context queue intact instead of skipping through it", async () => {
    const { store, result } = setup();
    store.set(queueAtom, tracks(3));
    playResult = () => Promise.reject(proxyBlocked);

    await act(async () => {
      await result.current.playNext();
    });

    // The failure mode this guards: a blocked proxy refuses every track
    // identically, so classifying it as "unplayable" would walk the whole queue
    // one refusal at a time and leave the user with an empty queue, three
    // "Track unavailable — skipping" toasts, and no explanation.
    expect(store.get(queueAtom).map((t) => t.id)).toEqual([1, 2, 3]);
    expect(store.get(currentTrackAtom)).toBeNull();
    // The skip counter is for tracks that are genuinely gone; a refused
    // connection must not spend it.
    expect(store.get(consecutiveFailCountAtom)).toBe(0);
    // And the user is told why, with the backend's own words — the reason lives
    // in `message.reason`, an object, so a naive read would have shown
    // "[object Object]" or the generic "Playback failed".
    expect(screen.getByText("proxy port must not be 0")).toBeTruthy();
    expect(screen.queryByText(/Track unavailable/)).toBeNull();
  });

  it("leaves the manual queue intact too", async () => {
    const { store, result } = setup();
    store.set(manualQueueAtom, tracks(2));
    store.set(queueAtom, tracks(2));
    playResult = () => Promise.reject(proxyBlocked);

    await act(async () => {
      await result.current.playNext();
    });

    expect(store.get(manualQueueAtom).map((t) => t.id)).toEqual([1, 2]);
    // Bailing out of the manual queue must not fall through into the context
    // queue either — that would drain both.
    expect(store.get(queueAtom).map((t) => t.id)).toEqual([1, 2]);
    expect(store.get(consecutiveFailCountAtom)).toBe(0);
  });

  it("still advances past a genuinely unplayable track", async () => {
    // The complement: this is the behaviour the block guard must not break.
    const { store, result } = setup();
    store.set(queueAtom, tracks(3));
    let calls = 0;
    playResult = () => {
      calls += 1;
      return calls === 1
        ? Promise.reject({ kind: "Api", message: { status: 404, body: "" } })
        : Promise.resolve({});
    };

    await act(async () => {
      await result.current.playNext();
    });

    expect(calls).toBe(2);
    expect(store.get(currentTrackAtom)?.id).toBe(2);
    expect(store.get(queueAtom).map((t) => t.id)).toEqual([3]);
  });
});

describe("repeat-one says why when a track is refused", () => {
  beforeEach(() => {
    // No vitest globals, so @testing-library's auto-cleanup never registers and
    // earlier cases' toasts linger in the document — unmount them explicitly
    // before asserting on what is NOT shown.
    cleanup();
    localStorage.clear();
    playResult = () => Promise.resolve({});
  });

  const proxyBlocked = {
    kind: "ProxyBlocked",
    message: { reason: "high-resolution audio cannot be proxied here" },
  };

  it("reports a coded playback error as text", async () => {
    const { result } = setup();
    playResult = () =>
      Promise.reject({
        kind: "User",
        message: { code: "audio.rateUnsupported", detail: "96" },
      });
    const seen: unknown[] = [];
    const onError = (e: Event) => seen.push((e as CustomEvent).detail);
    window.addEventListener("playback-error", onError);
    try {
      await act(async () => {
        await result.current.playTrack(track({ id: 8 }));
      });
    } finally {
      window.removeEventListener("playback-error", onError);
    }
    expect(seen).toEqual([
      "DAC doesn't support 96kHz — turn off bit-perfect mode for compatibility",
    ]);
  });

  it("does not fail silently when repeat-one hits a blocked proxy", async () => {
    // Precondition: the helper already reads ProxyBlocked's object `message`.
    expect(getProxyBlockedReason(proxyBlocked)).toContain("cannot be proxied");

    const { store, result } = setup();
    store.set(repeatAtom, 2);
    store.set(currentTrackAtom, track({ id: 7, title: "Looped" }));
    playResult = () => Promise.reject(proxyBlocked);

    const seen: string[] = [];
    const onError = (e: Event) =>
      seen.push(String((e as CustomEvent).detail ?? ""));
    window.addEventListener("playback-error", onError);
    try {
      await act(async () => {
        await result.current.playNext();
      });
    } finally {
      window.removeEventListener("playback-error", onError);
    }

    // The real bug: the repeat-one chain ended at `isUnplayableError` with no
    // final `else`, so a refusal produced no toast and no event — the song just
    // stopped and nothing said why.
    expect(seen).toEqual(["high-resolution audio cannot be proxied here"]);
    // Repeat-one replays in place; the refusal must not be mistaken for a dead
    // track, and must not drop the track that is still loaded.
    expect(screen.queryByText(/Track unavailable/)).toBeNull();
    expect(store.get(currentTrackAtom)?.id).toBe(7);
  });
});

describe("queue epoch and shuffle-play primitives", () => {
  beforeEach(() => {
    localStorage.clear();
    vi.restoreAllMocks();
    // An earlier describe leaves play_tidal_track rejecting; reset it.
    playResult = () => Promise.resolve({});
    cleanup();
  });

  it("bumps the epoch on queue replacement but not on reorder or append", () => {
    const { store, result } = setup();
    act(() => {
      result.current.setQueueTracks(tracks(3));
    });
    expect(store.get(queueEpochAtom)).toBe(1);
    act(() => {
      result.current.setQueueTracks(tracks(3), { reorder: true });
      result.current.appendToQueue([track({ id: 9 })]);
    });
    expect(store.get(queueEpochAtom)).toBe(1);
    act(() => {
      result.current.setShuffledQueue(tracks(3));
      result.current.clearQueue();
    });
    expect(store.get(queueEpochAtom)).toBe(3);
  });

  it("playAllFromSource({ shuffle }) shuffles but leaves shuffle mode off", async () => {
    const { store, result } = setup();
    vi.spyOn(Math, "random").mockReturnValue(0.99);
    let started = false;
    await act(async () => {
      started = await result.current.playAllFromSource(tracks(5), {
        shuffle: true,
      });
    });
    expect(started).toBe(true);
    expect(store.get(shuffleAtom)).toBe(false);
    expect(store.get(originalQueueAtom)).toBeNull();
    expect(store.get(currentTrackAtom)?.id).toBe(5);
    expect(
      store
        .get(queueAtom)
        .map((t) => t.id)
        .sort(),
    ).toEqual([1, 2, 3, 4]);
    expect(store.get(queueEpochAtom)).toBe(1);
  });

  it("playAllFromSource returns false and changes nothing when nothing is playable", async () => {
    const { store, result } = setup();
    store.set(allowExplicitAtom, false);
    let started = true;
    await act(async () => {
      started = await result.current.playAllFromSource([
        track({ id: 1, explicit: true } as Partial<Track>),
      ]);
    });
    expect(started).toBe(false);
    expect(store.get(queueEpochAtom)).toBe(0);
    expect(store.get(currentTrackAtom)).toBeNull();
  });

  it("appendToQueue({ shuffle }) inserts at random positions with shuffle mode off", () => {
    const { store, result } = setup();
    act(() => {
      result.current.setQueueTracks(tracks(3));
    });
    vi.spyOn(Math, "random").mockReturnValue(0);
    act(() => {
      result.current.appendToQueue([track({ id: 10 }), track({ id: 11 })], {
        shuffle: true,
      });
    });
    // Math.random() === 0 inserts right after the head, which never moves.
    expect(store.get(queueAtom)[0].id).toBe(1);
    expect(store.get(queueAtom).map((t) => t.id)).toEqual([1, 11, 10, 2, 3]);
    expect(store.get(originalQueueAtom)).toBeNull();
    expect(store.get(shuffleAtom)).toBe(false);
  });

  it("appendToQueue({ source }) updates the matching context source, not the playing item's", () => {
    const { store, result } = setup();
    const ctx = { type: "playlist", id: "p1", name: "P", tracks: [] };
    const item = { type: "album", id: 5, name: "A", tracks: [] };
    act(() => {
      store.set(playbackSourceAtom, item as never);
      store.set(contextSourceAtom, ctx as never);
      result.current.appendToQueue([track({ id: 10 })], {
        source: { type: "playlist", id: "p1" },
      });
    });
    expect(store.get(contextSourceAtom)?.tracks.map((t) => t.id)).toEqual([10]);
    expect(store.get(playbackSourceAtom)?.tracks).toHaveLength(0);
    expect(store.get(queueAtom).map((t) => t.id)).toEqual([10]);
  });

  it("appendToQueue({ source }) prefers the context source when both match", () => {
    const { store, result } = setup();
    const ctx = { type: "playlist", id: "p1", name: "P", tracks: [] };
    const item = { type: "playlist", id: "p1", name: "P", tracks: [] };
    act(() => {
      store.set(playbackSourceAtom, item as never);
      store.set(contextSourceAtom, ctx as never);
      result.current.appendToQueue([track({ id: 10 })], {
        source: { type: "playlist", id: "p1" },
      });
    });
    expect(store.get(contextSourceAtom)?.tracks.map((t) => t.id)).toEqual([10]);
    expect(store.get(playbackSourceAtom)?.tracks).toHaveLength(0);
  });

  it("shuffled append still drops explicit tracks", () => {
    const { store, result } = setup();
    act(() => {
      store.set(allowExplicitAtom, false);
      result.current.setQueueTracks(tracks(2));
      result.current.appendToQueue(
        [
          track({ id: 10, explicit: true } as Partial<Track>),
          track({ id: 11 }),
        ],
        { shuffle: true },
      );
    });
    expect(store.get(queueAtom).map((t) => t.id)).not.toContain(10);
    expect(store.get(queueAtom).map((t) => t.id)).toContain(11);
  });
});

describe("AI content filter", () => {
  beforeEach(() => {
    cleanup();
    localStorage.clear();
    vi.restoreAllMocks();
    playResult = () => Promise.resolve({});
    vi.mocked(invoke).mockClear();
  });
  const human = (id: number) => track({ id, title: `h${id}` });
  const synth = (id: number) => track({ id, title: `ai${id}`, ai: true });

  it("setQueueTracks drops ai tracks when AI is off", () => {
    const { result, store } = setup();
    store.set(allowAiAtom, false);
    act(() => result.current.setQueueTracks([human(1), synth(2), human(3)]));
    expect(store.get(queueAtom).map((t) => t.id)).toEqual([1, 3]);
  });
  it("setQueueTracks keeps ai tracks when AI is on", () => {
    const { result, store } = setup();
    act(() => result.current.setQueueTracks([human(1), synth(2)]));
    expect(store.get(queueAtom).map((t) => t.id)).toEqual([1, 2]);
  });
  it("addToQueue and playNextInQueue ignore ai tracks when AI is off", () => {
    const { result, store } = setup();
    store.set(allowAiAtom, false);
    act(() => {
      result.current.addToQueue(synth(9));
      result.current.playNextInQueue(synth(8));
    });
    expect(store.get(manualQueueAtom)).toEqual([]);
  });
  it("queueMany leaves out ai tracks when AI is off", () => {
    const { result, store } = setup();
    store.set(allowAiAtom, false);
    act(() =>
      result.current.queueMany(
        [{ track: synth(9) }, { track: human(1) }],
        "end",
      ),
    );
    expect(ids(store.get(manualQueueAtom))).toEqual([1]);
  });
  it("playTrack refuses an ai track without invoking playback", async () => {
    const { result, store } = setup();
    store.set(allowAiAtom, false);
    let res: unknown;
    await act(async () => {
      res = await result.current.playTrack(synth(5));
    });
    expect(res).toEqual({ ok: false, reason: "filtered" });
    expect(vi.mocked(invoke)).not.toHaveBeenCalledWith(
      "play_tidal_track",
      expect.anything(),
    );
    expect(store.get(currentTrackAtom)).toBeNull();
    expect(
      screen.getByText("AI content is turned off in Settings"),
    ).toBeTruthy();
  });
  it("playSingle on a blocked track keeps the queue", async () => {
    const { result, store } = setup();
    act(() => result.current.setQueueTracks([human(1)]));
    store.set(allowAiAtom, false);
    await act(async () => {
      await result.current.playSingle(synth(4));
    });
    expect(store.get(queueAtom).map((t) => t.id)).toEqual([1]);
    expect(store.get(queueEpochAtom)).toBe(1);
  });
  it("playFromSource on a blocked track leaves the queue untouched", async () => {
    const { result, store } = setup();
    act(() => result.current.setQueueTracks([human(1), human(2)]));
    store.set(allowAiAtom, false);
    vi.mocked(invoke).mockClear();
    await act(async () => {
      await result.current.playFromSource(synth(7), [
        human(6),
        synth(7),
        human(8),
      ]);
    });
    expect(store.get(queueAtom).map((t) => t.id)).toEqual([1, 2]);
    expect(store.get(queueEpochAtom)).toBe(1);
    expect(vi.mocked(invoke)).not.toHaveBeenCalledWith(
      "play_tidal_track",
      expect.anything(),
    );
  });
  it("playNext skips an ai track sitting in the queue", async () => {
    const { result, store } = setup();
    store.set(allowAiAtom, false);
    store.set(queueAtom, [
      { ...synth(2), _qid: "a" },
      { ...human(3), _qid: "b" },
    ]);
    await act(async () => {
      await result.current.playNext({ explicit: true });
    });
    expect(store.get(currentTrackAtom)?.id).toBe(3);
    expect(store.get(queueAtom)).toEqual([]);
    expect(store.get(consecutiveFailCountAtom)).toBe(0);
  });
  it("playPrevious with empty history walks back past a blocked source track", async () => {
    const { result, store } = setup();
    store.set(allowAiAtom, false);
    store.set(playbackSourceAtom, {
      type: "playlist",
      id: "p1",
      name: "P",
      tracks: [human(1), synth(2), human(3)],
    } as never);
    store.set(currentTrackAtom, human(3));
    await act(async () => {
      await result.current.playPrevious();
    });
    expect(store.get(currentTrackAtom)?.id).toBe(1);
  });
  it("playAllFromSource returns false when every track is ai", async () => {
    const { result, store } = setup();
    store.set(allowAiAtom, false);
    expect(await result.current.playAllFromSource([synth(1), synth(2)])).toBe(
      false,
    );
  });
});

describe("a locked volume says so", () => {
  beforeEach(() => localStorage.clear()); // volumeAtom persists
  it("setVolume under bit-perfect audio changes nothing and pings the TV indicator", async () => {
    const { store, result } = setup();
    act(() => {
      store.set(bitPerfectAtom, true);
      store.set(volumeAtom, 0.4);
    });
    await act(() => result.current.setVolume(0.3));
    expect(store.get(volumeAtom)).toBe(0.4);
    expect(store.get(tvVolumeLockedPingAtom)).toBe(1);
  });
  it("video volume under bit-perfect still changes and does not ping", async () => {
    const { store, result } = setup();
    act(() => {
      store.set(bitPerfectAtom, true);
      store.set(currentVideoAtom, {
        id: 9,
        title: "V",
        duration: 100,
      } as TidalVideo);
    });
    vi.mocked(invoke).mockClear();
    await act(() => result.current.setVolume(0.3));
    expect(store.get(volumeAtom)).toBe(0.3);
    expect(store.get(tvVolumeLockedPingAtom)).toBe(0);
    // The audio pipeline stays at unity for bit-perfect.
    expect(invoke).not.toHaveBeenCalledWith("set_volume", expect.anything());
  });
  it("an unlocked volume reaches the audio pipeline", async () => {
    const { store, result } = setup();
    vi.mocked(invoke).mockClear();
    await act(() => result.current.setVolume(0.3));
    expect(store.get(volumeAtom)).toBe(0.3);
    expect(invoke).toHaveBeenCalledWith("set_volume", { level: 0.3 });
    expect(store.get(tvVolumeLockedPingAtom)).toBe(0);
  });
});

describe("manual queue survives like TIDAL", () => {
  beforeEach(() => {
    localStorage.clear();
    playResult = () => Promise.resolve({});
  });

  it("playFromSource keeps the manual queue and replaces the context", async () => {
    const { store, result } = setup();
    store.set(manualQueueAtom, [track({ id: 100 }), track({ id: 101 })]);
    store.set(queueAtom, tracks(3));
    await act(() => result.current.playFromSource(c[0], c, src("album", c)));
    expect(ids(store.get(manualQueueAtom))).toEqual([100, 101]);
    expect(ids(store.get(queueAtom))).toEqual([11, 12]);
    expect(store.get(playbackSourceAtom)?.type).toBe("album");
  });

  it("playFromSource keeps the manual queue with global shuffle on", async () => {
    const { store, result } = setup();
    store.set(shuffleAtom, true);
    store.set(manualQueueAtom, [track({ id: 100 }), track({ id: 101 })]);
    store.set(queueAtom, tracks(3));
    await act(() => result.current.playFromSource(c[0], c, src("album", c)));
    expect(ids(store.get(manualQueueAtom))).toEqual([100, 101]);
    expect(ids(store.get(queueAtom)).sort()).toEqual([11, 12]);
  });

  it("playSingle keeps the manual queue and empties the context", async () => {
    const { store, result } = setup();
    store.set(manualQueueAtom, [track({ id: 100 })]);
    store.set(queueAtom, tracks(3));
    store.set(playbackSourceAtom, {
      type: "album",
      id: "a",
      name: "A",
      tracks: [],
    });
    await act(() => result.current.playSingle(c[0]));
    expect(ids(store.get(manualQueueAtom))).toEqual([100]);
    expect(store.get(queueAtom)).toEqual([]);
    expect(store.get(playbackSourceAtom)).toBeNull();
  });

  it("Play on an album clears both queues", async () => {
    const { store, result } = setup();
    store.set(manualQueueAtom, [track({ id: 100 })]);
    await act(() => result.current.playAllFromSource(c, src("album", c)));
    expect(store.get(manualQueueAtom)).toEqual([]);
    expect(ids(store.get(queueAtom))).toEqual([11, 12]);
  });

  it("Shuffle on a playlist clears both queues", async () => {
    const { store, result } = setup();
    store.set(manualQueueAtom, [track({ id: 100 })]);
    await act(() =>
      result.current.playAllFromSource(c, {
        ...src("playlist", c),
        shuffle: true,
      }),
    );
    expect(store.get(manualQueueAtom)).toEqual([]);
    expect(store.get(queueAtom)).toHaveLength(2);
  });

  it("Play on favorites clears both queues", async () => {
    const { store, result } = setup();
    store.set(manualQueueAtom, [track({ id: 100 })]);
    await act(() => result.current.playAllFromSource(c, src("favorites", c)));
    expect(store.get(manualQueueAtom)).toEqual([]);
  });

  it.each([
    ["artist", false],
    ["artist", true],
    ["artist-tracks", false],
    ["artist-tracks", true],
  ])("%s Play (shuffle=%s) keeps the manual queue", async (type, shuffle) => {
    const { store, result } = setup();
    store.set(manualQueueAtom, [track({ id: 100 }), track({ id: 101 })]);
    await act(() =>
      result.current.playAllFromSource(c, { ...src(type, c), shuffle }),
    );
    expect(ids(store.get(manualQueueAtom))).toEqual([100, 101]);
    const playing = store.get(currentTrackAtom)?.id;
    expect(ids(store.get(queueAtom)).sort()).toEqual(
      ids(c).filter((id) => id !== playing),
    );
  });

  it("play_now with no source clears the manual queue", async () => {
    const { store, result } = setup();
    store.set(manualQueueAtom, [track({ id: 100 })]);
    await act(() => result.current.playAllFromSource(c));
    expect(store.get(manualQueueAtom)).toEqual([]);
  });

  it("stash points at the new context after a manual track was playing", async () => {
    const { store, result } = setup();
    // A queued track (tagged with its own _source) is playing; Album A is stashed.
    store.set(playbackSourceAtom, {
      type: "playlist",
      id: "m",
      name: "M",
      tracks: [],
    });
    store.set(contextSourceAtom, {
      type: "album",
      id: "A",
      name: "A",
      tracks: [],
    });
    store.set(manualQueueAtom, [
      {
        ...track({ id: 100 }),
        _source: { type: "playlist", id: "m", name: "M" },
      } as Track,
    ]);
    await act(() =>
      result.current.playFromSource(c[0], c, {
        source: { type: "album", id: "C", name: "C", allTracks: c },
      }),
    );
    // The manual drain resets the re-entry guard itself.
    await act(() => result.current.playNext());
    expect(store.get(currentTrackAtom)?.id).toBe(100);
    await act(() => result.current.playNext());
    expect(store.get(playbackSourceAtom)?.id).toBe("C");
    expect(store.get(contextSourceAtom)).toBeNull();
  });
});

describe("rate-limited click", () => {
  const rateLimited = { kind: "Api", message: { status: 429, body: "" } };

  beforeEach(() => {
    cleanup();
    localStorage.clear();
    vi.useFakeTimers();
    vi.mocked(invoke).mockClear();
    let calls = 0;
    playResult = () => {
      calls += 1;
      return calls === 1 ? Promise.reject(rateLimited) : Promise.resolve({});
    };
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("stops the old track and retries the clicked album track", async () => {
    const { store, result } = setup();
    store.set(manualQueueAtom, [track({ id: 100 })]);
    await act(() => result.current.playFromSource(c[0], c, src("album", c)));
    expect(vi.mocked(invoke)).toHaveBeenCalledWith("stop_track");
    expect(ids(store.get(manualQueueAtom))).toEqual([100]);
    await act(() => vi.advanceTimersByTimeAsync(7000));
    expect(store.get(currentTrackAtom)?.id).toBe(10);
    expect(ids(store.get(manualQueueAtom))).toEqual([100]);
  });

  it("a retried track that turns out dead moves to the next album track", async () => {
    let calls = 0;
    playResult = () => {
      calls += 1;
      if (calls === 1) return Promise.reject(rateLimited);
      if (calls === 2)
        return Promise.reject({
          kind: "Api",
          message: { status: 404, body: "" },
        });
      return Promise.resolve({});
    };
    const { store, result } = setup();
    store.set(manualQueueAtom, [track({ id: 100 })]);
    await act(() => result.current.playFromSource(c[0], c, src("album", c)));
    await act(() => vi.advanceTimersByTimeAsync(7000));
    expect(store.get(currentTrackAtom)?.id).toBe(11);
    expect(ids(store.get(manualQueueAtom))).toEqual([100]);
  });

  it("retries the first artist top track", async () => {
    const { store, result } = setup();
    store.set(manualQueueAtom, [track({ id: 100 })]);
    await act(() => result.current.playAllFromSource(c, src("artist", c)));
    expect(vi.mocked(invoke)).toHaveBeenCalledWith("stop_track");
    await act(() => vi.advanceTimersByTimeAsync(7000));
    expect(store.get(currentTrackAtom)?.id).toBe(10);
    expect(ids(store.get(manualQueueAtom))).toEqual([100]);
  });

  it("retries a single top-hit play", async () => {
    const { store, result } = setup();
    store.set(manualQueueAtom, [track({ id: 100 })]);
    await act(() => result.current.playSingle(track({ id: 7 })));
    expect(vi.mocked(invoke)).toHaveBeenCalledWith("stop_track");
    await act(() => vi.advanceTimersByTimeAsync(7000));
    expect(store.get(currentTrackAtom)?.id).toBe(7);
    expect(ids(store.get(manualQueueAtom))).toEqual([100]);
  });

  it("an abandoned retry leaves no trace", async () => {
    const { store, result } = setup();
    store.set(manualQueueAtom, [track({ id: 100 })]);
    await act(() => result.current.playFromSource(c[0], c, src("album", c)));
    vi.setSystemTime(Date.now() + 1000);
    await act(() => result.current.playFromQueue(0));
    await act(() => vi.advanceTimersByTimeAsync(7000));
    expect(store.get(currentTrackAtom)?.id).toBe(100);
    expect(ids(store.get(queueAtom))).toEqual([11, 12]);
  });

  it("a video started during the cooldown cancels the retry", async () => {
    const { store, result } = setup();
    await act(() => result.current.playFromSource(c[0], c, src("album", c)));
    vi.setSystemTime(Date.now() + 1000);
    await act(() =>
      result.current.playSingle(
        track({ id: 50, itemType: "video" } as Partial<Track>),
      ),
    );
    await act(() => vi.advanceTimersByTimeAsync(7000));
    expect(store.get(currentTrackAtom)?.id).toBe(50);
  });

  it("a video started while a song loads ends the loading", async () => {
    playResult = () => new Promise(() => {});
    const { result } = setup();
    act(() => void result.current.playSingle(c[0]));
    await act(() => vi.advanceTimersByTimeAsync(1000));
    expect(isPlaybackLoading()).toBe(true);
    await act(() =>
      result.current.playSingle(
        track({ id: 50, itemType: "video" } as Partial<Track>),
      ),
    );
    expect(isPlaybackLoading()).toBe(false);
  });

  it("a newer click from another component cancels the older retry", async () => {
    let calls = 0;
    playResult = () => {
      calls += 1;
      return calls <= 2 ? Promise.reject(rateLimited) : Promise.resolve({});
    };
    const store = createStore();
    const wrapper = ({ children }: PropsWithChildren) => (
      <Provider store={store}>
        <ToastProvider>{children}</ToastProvider>
      </Provider>
    );
    const a = renderHook(() => usePlaybackActions(), { wrapper }).result;
    const b = renderHook(() => usePlaybackActions(), { wrapper }).result;
    await act(() => a.current.playFromSource(c[0], c, src("album", c)));
    vi.setSystemTime(Date.now() + 1000);
    await act(() => b.current.playFromSource(c[1], c, src("album", c)));
    await act(() => vi.advanceTimersByTimeAsync(7000));
    expect(calls).toBe(3);
    expect(store.get(currentTrackAtom)?.id).toBe(11);
  });

  it("a retried queue track that turns out dead does not jump ahead of the queue", async () => {
    let calls = 0;
    playResult = () => {
      calls += 1;
      if (calls === 1) return Promise.reject(rateLimited);
      if (calls === 2)
        return Promise.reject({
          kind: "Api",
          message: { status: 404, body: "" },
        });
      return Promise.resolve({});
    };
    const { store, result } = setup();
    store.set(manualQueueAtom, [track({ id: 100 }), track({ id: 101 })]);
    store.set(queueAtom, [track({ id: 10 }), track({ id: 11 })]);
    await act(() => result.current.playFromQueue(0));
    await act(() => vi.advanceTimersByTimeAsync(7000));
    expect(calls).toBe(2);
    expect(store.get(currentTrackAtom)).toBeNull();
    expect(ids(store.get(manualQueueAtom))).toEqual([101]);
    expect(ids(store.get(queueAtom))).toEqual([10, 11]);
  });

  it("clearing the queue during the cooldown cancels the retry", async () => {
    const { store, result } = setup();
    await act(() => result.current.playFromSource(c[0], c, src("album", c)));
    act(() => result.current.clearQueue());
    await act(() => vi.advanceTimersByTimeAsync(7000));
    expect(
      vi
        .mocked(invoke)
        .mock.calls.filter(([cmd]) => cmd === "play_tidal_track"),
    ).toHaveLength(1);
    expect(store.get(currentTrackAtom)).toBeNull();
  });

  it.each([
    ["the history", { history: [track({ id: 20 })] }],
    ["the source", { history: [] }],
  ])("Previous from %s cancels the retry", async (_name, { history }) => {
    const { store, result } = setup();
    store.set(currentTrackAtom, c[1]);
    await act(() => result.current.playTrack(c[2], { retryOnRateLimit: true }));
    store.set(historyAtom, history);
    store.set(playbackSourceAtom, {
      type: "album",
      id: "x",
      name: "X",
      tracks: c,
    } as never);
    await act(() => result.current.playPrevious());
    const now = store.get(currentTrackAtom)?.id;
    expect(now).toBe(history[0]?.id ?? 10);
    await act(() => vi.advanceTimersByTimeAsync(7000));
    expect(store.get(currentTrackAtom)?.id).toBe(now);
  });

  it("an automatic advance into a 429 leaves the old track playing", async () => {
    const { store, result } = setup();
    store.set(queueAtom, [track({ id: 10 }), track({ id: 11 })]);
    await act(() => result.current.playNext());
    const cmds = vi.mocked(invoke).mock.calls.map(([cmd]) => cmd);
    expect(cmds).toContain("play_tidal_track");
    expect(cmds.slice(cmds.indexOf("play_tidal_track"))).not.toContain(
      "stop_track",
    );
    expect(ids(store.get(queueAtom))).toEqual([10, 11]);
  });
});

describe("a dead clicked track", () => {
  const notFound = { kind: "Api", message: { status: 404, body: "" } };

  beforeEach(() => {
    cleanup();
    localStorage.clear();
    let calls = 0;
    playResult = () => {
      calls += 1;
      return calls === 1 ? Promise.reject(notFound) : Promise.resolve({});
    };
  });

  it("a dead clicked track moves to the next album track, not the queued one", async () => {
    const { store, result } = setup();
    store.set(manualQueueAtom, [track({ id: 100 })]);
    await act(() => result.current.playFromSource(c[0], c, src("album", c)));
    expect(store.get(currentTrackAtom)?.id).toBe(11);
    expect(ids(store.get(manualQueueAtom))).toEqual([100]);
  });

  it("a dead first artist top track moves to the next top track", async () => {
    const { store, result } = setup();
    store.set(manualQueueAtom, [track({ id: 100 })]);
    await act(() => result.current.playAllFromSource(c, src("artist", c)));
    expect(store.get(currentTrackAtom)?.id).toBe(11);
    expect(ids(store.get(manualQueueAtom))).toEqual([100]);
  });

  it("falls back to the queued track when the collection has nothing left", async () => {
    const { store, result } = setup();
    store.set(manualQueueAtom, [track({ id: 100 })]);
    await act(() =>
      result.current.playFromSource(c[0], [c[0]], src("album", [c[0]])),
    );
    expect(store.get(currentTrackAtom)?.id).toBe(100);
    expect(store.get(manualQueueAtom)).toEqual([]);
  });

  it("falls back to the queued track when every album track 404s", async () => {
    playResult = (args) =>
      args?.trackId === 100 ? Promise.resolve({}) : Promise.reject(notFound);
    const { store, result } = setup();
    store.set(manualQueueAtom, [track({ id: 100 })]);
    await act(() => result.current.playFromSource(c[0], c, src("album", c)));
    expect(store.get(currentTrackAtom)?.id).toBe(100);
    expect(store.get(manualQueueAtom)).toEqual([]);
  });
});

describe("tracks greyed out by their metadata", () => {
  const notFound = { kind: "Api", message: { status: 404, body: "" } };
  const grey = (id: number) => track({ id, streamReady: false });
  const played = () =>
    vi
      .mocked(invoke)
      .mock.calls.filter(([cmd]) => cmd === "play_tidal_track")
      .map(([, args]) => (args as { trackId: number }).trackId);

  beforeEach(() => {
    cleanup();
    localStorage.clear();
    vi.mocked(invoke).mockClear();
    playResult = () => Promise.resolve({});
  });

  it("a run of them in the queue plays the next playable track", async () => {
    const { store, result } = setup();
    store.set(queueAtom, [grey(1), grey(2), grey(3), grey(4), ...c]);
    await act(() => result.current.playNext());
    expect(played()).toEqual([10]);
    expect(store.get(currentTrackAtom)?.id).toBe(10);
    expect(ids(store.get(queueAtom))).toEqual([11, 12]);
    expect(store.get(consecutiveFailCountAtom)).toBe(0);
    expect(screen.queryByText(/Multiple tracks failed/)).toBeNull();
    expect(screen.getAllByText("Track unavailable — skipping")).toHaveLength(1);
  });

  it("a run of them in the manual queue plays the next playable track", async () => {
    const { store, result } = setup();
    store.set(manualQueueAtom, [grey(1), grey(2), grey(3), track({ id: 100 })]);
    store.set(queueAtom, c);
    await act(() => result.current.playNext());
    expect(store.get(currentTrackAtom)?.id).toBe(100);
    expect(store.get(manualQueueAtom)).toEqual([]);
    expect(ids(store.get(queueAtom))).toEqual([10, 11, 12]);
    expect(screen.queryByText(/Multiple tracks failed/)).toBeNull();
  });

  it("an all-grey queue ends playback without the failure message", async () => {
    const { store, result } = setup();
    store.set(isPlayingAtom, true);
    store.set(queueAtom, [grey(1), grey(2), grey(3), grey(4)]);
    await act(() => result.current.playNext());
    expect(played()).toEqual([]);
    expect(store.get(queueAtom)).toEqual([]);
    expect(store.get(isPlayingAtom)).toBe(false);
    expect(screen.queryByText(/Multiple tracks failed/)).toBeNull();
  });

  it("repeat-all over an all-grey list stops instead of looping", async () => {
    const { store, result } = setup();
    const all = [grey(1), grey(2), grey(3)];
    store.set(repeatAtom, 1);
    store.set(isPlayingAtom, true);
    store.set(playbackSourceAtom, {
      type: "playlist",
      id: "p",
      name: "P",
      tracks: all,
    } as never);
    store.set(queueAtom, all);
    await act(() => result.current.playNext());
    expect(played()).toEqual([]);
    expect(store.get(isPlayingAtom)).toBe(false);
  });

  it.each([
    ["online", track({ id: 1 })],
    ["local", localSong(1)],
  ])(
    "repeat-all gives up on a single %s track that is slow to fail",
    async (_kind, only) => {
      vi.useFakeTimers();
      playResult = () =>
        new Promise((_, reject) => setTimeout(() => reject(notFound), 260));
      const { store, result } = setup();
      store.set(repeatAtom, 1);
      store.set(currentTrackAtom, only);
      store.set(playbackSourceAtom, {
        type: "playlist",
        id: "p",
        name: "P",
        tracks: [only],
      } as never);
      act(() => void result.current.playNext());
      await act(() => vi.advanceTimersByTimeAsync(1000));
      expect(
        screen.getByText("Multiple tracks failed to play — stopped"),
      ).toBeTruthy();
      expect(screen.queryByText("Track unavailable — skipping")).toBeNull();
      await act(() => vi.advanceTimersByTimeAsync(3000));
      vi.useRealTimers();
      expect(played()).toHaveLength(3);
      expect(store.get(isPlayingAtom)).toBe(false);
    },
  );

  it("real load failures still stop playback after three", async () => {
    playResult = () => Promise.reject(notFound);
    const { store, result } = setup();
    store.set(queueAtom, [track({ id: 1 }), grey(50), ...tracks(4).slice(1)]);
    await act(() => result.current.playNext());
    expect(played()).toEqual([1, 2, 3]);
    expect(ids(store.get(queueAtom))).toEqual([4]);
    expect(store.get(isPlayingAtom)).toBe(false);
    expect(
      screen.getByText("Multiple tracks failed to play — stopped"),
    ).toBeTruthy();
  });
});

describe("Play after a playback error", () => {
  beforeEach(() => {
    cleanup();
    localStorage.clear();
    clearResumePoint();
    vi.mocked(invoke).mockClear();
    playResult = () => Promise.resolve({});
  });

  const playCalls = () =>
    vi
      .mocked(invoke)
      .mock.calls.filter(([cmd]) => cmd === "play_tidal_track")
      .map(([, args]) => args as { startSecs?: number | null } | undefined);

  it("resumes the track where the error stopped it, once", async () => {
    const { store, result } = setup();
    store.set(currentTrackAtom, track({ id: 1, duration: 100 }));
    setResumePoint(1, 42);
    await act(() => result.current.resumeTrack());
    expect(playCalls()).toEqual([
      expect.objectContaining({ trackId: 1, startSecs: 42 }),
    ]);
    expect(vi.mocked(invoke)).toHaveBeenCalledWith("notify_track_resumed");
    expect(vi.mocked(invoke)).not.toHaveBeenCalledWith(
      "notify_track_started",
      expect.anything(),
    );

    await act(() => result.current.resumeTrack());
    expect(playCalls()[1]).toEqual(
      expect.objectContaining({ trackId: 1, startSecs: null }),
    );
  });

  it("keeps the resume point when the play fails", async () => {
    const { store, result } = setup();
    store.set(currentTrackAtom, track({ id: 1, duration: 100 }));
    setResumePoint(1, 42);
    playResult = () => Promise.reject({ kind: "Network", message: "down" });
    await act(() => result.current.resumeTrack());
    playResult = () => Promise.resolve({});
    await act(() => result.current.resumeTrack());
    expect(playCalls().map((a) => a?.startSecs)).toEqual([42, 42]);
  });

  it("a seek while stopped moves where Play resumes", async () => {
    const { store, result } = setup();
    store.set(currentTrackAtom, track({ id: 1, duration: 100 }));
    setResumePoint(1, 42);
    vi.mocked(invoke).mockImplementationOnce(() =>
      Promise.reject("No active pipeline"),
    );
    await act(() => result.current.seekTo(70));
    await act(() => result.current.resumeTrack());
    expect(playCalls().map((a) => a?.startSecs)).toEqual([70]);
  });

  it("an error that beats the play reply keeps its resume point and stays stopped", async () => {
    const { store, result } = setup();
    store.set(currentTrackAtom, track({ id: 1, duration: 100 }));
    setResumePoint(1, 42);
    playResult = () => {
      noteAudioError();
      setResumePoint(1, 43);
      return Promise.resolve({});
    };
    await act(() => result.current.resumeTrack());
    expect(store.get(isPlayingAtom)).toBe(false);
    expect(vi.mocked(invoke)).not.toHaveBeenCalledWith("notify_track_resumed");
    playResult = () => Promise.resolve({});
    await act(() => result.current.resumeTrack());
    expect(playCalls().map((a) => a?.startSecs)).toEqual([42, 43]);
  });

  it("a seek while Play fetches the stream lands after it", async () => {
    const { store, result } = setup();
    store.set(currentTrackAtom, track({ id: 1, duration: 100 }));
    setResumePoint(1, 42);
    playResult = async () => {
      vi.mocked(invoke).mockImplementationOnce(() =>
        Promise.reject("No active pipeline"),
      );
      await result.current.seekTo(70);
      return {};
    };
    await act(() => result.current.resumeTrack());
    expect(playCalls().map((a) => a?.startSecs)).toEqual([42]);
    // The first, refused while there was no pipeline; then the one after Play.
    const seeks = vi
      .mocked(invoke)
      .mock.calls.filter(([cmd]) => cmd === "seek_track");
    expect(seeks).toEqual([
      ["seek_track", { positionSecs: 70 }],
      ["seek_track", { positionSecs: 70 }],
    ]);
  });

  it("Next that stops the track ends the listen, so Play starts over", async () => {
    const { store, result } = setup();
    store.set(currentTrackAtom, track({ id: 1, duration: 100 }));
    store.set(queueAtom, [track({ id: 2 })]);
    setResumePoint(1, 42);
    playResult = () => Promise.reject({ kind: "Network", message: "down" });
    await act(() => result.current.playNext({ explicit: true }));
    playResult = () => Promise.resolve({});
    store.set(currentTrackAtom, track({ id: 1, duration: 100 }));
    vi.mocked(invoke).mockClear();
    await act(() => result.current.resumeTrack());
    expect(playCalls().map((a) => a?.startSecs)).toEqual([null]);
  });

  it("starts from the top for another track, the first second, or the last two", async () => {
    const { store, result } = setup();
    store.set(currentTrackAtom, track({ id: 1, duration: 100 }));
    for (const [id, secs] of [
      [2, 42],
      [1, 0.5],
      [1, 98.5],
    ]) {
      setResumePoint(id, secs);
      await act(() => result.current.resumeTrack());
    }
    expect(playCalls().map((a) => a?.startSecs)).toEqual([null, null, null]);
  });
});

describe("what the scrobblers are told about a song", () => {
  const local = track({
    id: 2 ** 52,
    title: "Song",
    artist: { id: 0, name: "Artist" },
    album: { id: 2 ** 52 + 1, title: "Album", cover: "local:ab" },
    isrc: "USRC17607839",
    local: {
      format: "FLAC 16/44.1",
      tagged: true,
      albumArtist: "Various Artists",
      recordingMbid: "mbid",
    },
  });
  const started = () =>
    vi
      .mocked(invoke)
      .mock.calls.filter(([cmd]) => cmd === "notify_track_started")
      .map(([, args]) => (args as { payload: unknown }).payload);

  beforeEach(() => {
    cleanup();
    localStorage.clear();
    clearResumePoint();
    vi.mocked(invoke).mockClear();
    playResult = () => Promise.resolve({});
  });

  it("sends the same payload as ever for an online song", () => {
    const online = track({
      id: 7,
      title: "Song",
      artist: { id: 1, name: "Artist" },
      album: { id: 2, title: "Album" },
      trackNumber: 3,
      isrc: "USRC17607839",
    });
    const source = { type: "album", id: 2, name: "Album", tracks: [] };
    expect(buildTrackStartedPayload(online, true, source)).toStrictEqual({
      artist: "Artist",
      artistPrimary: "Artist",
      title: "Song",
      album: "Album",
      albumArtist: null,
      durationSecs: 100,
      trackNumber: 3,
      chosenByUser: true,
      isrc: "USRC17607839",
      trackId: 7,
      sourceType: "album",
      sourceId: "2",
    });
  });

  it("adds a local song's own tags", () => {
    const payload = buildTrackStartedPayload(local, true, null);
    expect(payload).toMatchObject({
      trackId: 2 ** 52,
      isrc: "USRC17607839",
      albumArtist: "Various Artists",
      recordingMbid: "mbid",
      scrobble: true,
    });
    expect(JSON.stringify(payload)).not.toContain("local:");
  });

  it("names the first of several artists where only one is taken", () => {
    const joined = { ...local, artist: { id: 0, name: "One, Two" } };
    expect(buildTrackStartedPayload(joined, true, null)).toMatchObject({
      artist: "One, Two",
      artistPrimary: "One, Two",
    });
    const several = {
      ...joined,
      local: { ...local.local!, mainArtist: "One" },
    };
    expect(buildTrackStartedPayload(several, true, null)).toMatchObject({
      artist: "One, Two",
      artistPrimary: "One",
    });
  });

  it("asks not to scrobble a local song without tags", () => {
    const untagged = track({
      id: 2 ** 52,
      local: { format: "MP3 320", tagged: false },
    });
    expect(buildTrackStartedPayload(untagged, true, null)).toMatchObject({
      albumArtist: null,
      recordingMbid: null,
      scrobble: false,
    });
  });

  it("sends the tags after a gapless advance and a restart too", async () => {
    const { store, result } = setup();
    const tags = {
      albumArtist: "Various Artists",
      recordingMbid: "mbid",
      scrobble: true,
    };
    act(() => result.current.advanceToTrack(local, {} as StreamInfo));
    expect(started()).toEqual([expect.objectContaining(tags)]);

    store.set(isPlayingAtom, false);
    await act(() => result.current.resumeTrack());
    expect(started()).toHaveLength(2);
    expect(started()[1]).toMatchObject(tags);
  });
});

describe("queueMany", () => {
  const entries = (from: number, n: number) =>
    tracks(n).map((t) => ({
      track: { ...t, id: from + t.id },
      source: { type: "album", id: 7, name: "A" },
    }));

  it.each(["next", "end"] as const)(
    "puts 20,000 songs in the queue with one write, in order: %s",
    (where) => {
      const { store, result } = setup();
      store.set(manualQueueAtom, [track({ id: 5 })]);
      let writes = 0;
      store.sub(manualQueueAtom, () => writes++);
      act(() => result.current.queueMany(entries(100, 20_000), where));

      expect(writes).toBe(1);
      const queue = store.get(manualQueueAtom) as QueuedTrack[];
      const added = where === "next" ? queue.slice(0, -1) : queue.slice(1);
      expect(queue[where === "next" ? 20_000 : 0].id).toBe(5);
      expect(ids(added)).toEqual(entries(100, 20_000).map((e) => e.track.id));
      expect(new Set(added.map((t) => t._qid)).size).toBe(20_000);
      expect(added[0]._source).toEqual({ type: "album", id: 7, name: "A" });
    },
  );

  it("writes nothing for an empty list", () => {
    const { store, result } = setup();
    const before = store.get(manualQueueAtom);
    act(() => result.current.queueMany([], "end"));
    expect(store.get(manualQueueAtom)).toBe(before);
  });
});

describe("the queue around local songs", () => {
  beforeEach(() => {
    cleanup();
    localStorage.clear();
    vi.mocked(invoke).mockClear();
    playResult = () => Promise.resolve({});
  });

  it.each([
    ["a local song", localSong(1)],
    ["an online track without a radio mix", track({ id: 5 })],
  ])("autoplay stops after %s", async (_name, last) => {
    const { store, result } = setup();
    store.set(autoplayAtom, true);
    store.set(currentTrackAtom, last);
    store.set(isPlayingAtom, true);
    await act(() => result.current.playNext());
    expect(store.get(isPlayingAtom)).toBe(false);
    const commands = vi.mocked(invoke).mock.calls.map(([cmd]) => cmd);
    expect(commands).not.toContain("get_mix_items");
    expect(commands).not.toContain("play_tidal_track");
  });

  it("predicts no gapless next between a local and an online song", () => {
    const { store, result } = setup();
    store.set(currentTrackAtom, localSong(1));
    store.set(queueAtom, [track({ id: 5 })]);
    expect(result.current.predictNextTrack()).toBeNull();
    store.set(queueAtom, [localSong(2)]);
    expect(result.current.predictNextTrack()?.id).toBe(localSong(2).id);
  });

  it("Previous after a pause plays, so the pause is over", async () => {
    const { store, result } = setup();
    store.set(historyAtom, [localSong(1)]);
    store.set(currentTrackAtom, localSong(2));
    await act(() => result.current.pauseTrack());
    await act(() => result.current.playPrevious());
    expect(store.get(isPlayingAtom)).toBe(true);
    expect(store.get(userPausedAtom)).toBe(false);
  });

  it("content filters let local songs through", async () => {
    const { store, result } = setup();
    store.set(allowExplicitAtom, false);
    store.set(allowAiAtom, false);
    act(() => result.current.setQueueTracks([localSong(1), localSong(2)]));
    act(() => result.current.addToQueue(localSong(3)));
    expect(store.get(queueAtom)).toHaveLength(2);
    await act(() => result.current.playNext());
    expect(store.get(currentTrackAtom)?.id).toBe(localSong(3).id);
  });
});

describe("a play overtaken while it was starting", () => {
  type Store = ReturnType<typeof createStore>;
  type Actions = ReturnType<typeof usePlaybackActions>;
  const from = { type: "local", id: "local", name: "Local" };
  const network = { kind: "Network", message: "down" };
  const commands = () => vi.mocked(invoke).mock.calls.map(([cmd]) => cmd);
  const count = (name: string) => commands().filter((c) => c === name).length;

  let reply: ReturnType<typeof deferred<unknown>>;

  beforeEach(() => {
    cleanup();
    localStorage.clear();
    clearResumePoint();
    markPlaybackLoading(false);
    vi.mocked(invoke).mockClear();
    vi.spyOn(console, "error").mockImplementation(() => {});
    reply = deferred<unknown>();
    playResult = () => reply.promise;
  });
  afterEach(() => {
    vi.useRealTimers();
    vi.mocked(console.error).mockRestore();
    playResult = () => Promise.resolve({});
  });

  /** Starts something and returns once its play waits for the reply. */
  const begin = async (start: () => Promise<unknown>) => {
    let done: Promise<unknown> = Promise.resolve();
    await act(async () => {
      done = start();
      await vi.waitFor(() => expect(count("play_tidal_track")).toBe(1));
    });
    return (settle: () => void) =>
      act(async () => {
        settle();
        await done;
      });
  };

  const starts: [string, (s: Store, a: Actions) => Promise<unknown>][] = [
    ["a click", (_s, a) => a.playSingle(localSong(1))],
    [
      "Next in the context queue",
      (s, a) => {
        s.set(queueAtom, [localSong(1), localSong(2)]);
        s.set(originalQueueAtom, [localSong(1), localSong(2)]);
        return a.playNext({ explicit: true });
      },
    ],
    [
      "Next in the manual queue",
      (s, a) => {
        s.set(manualQueueAtom, [
          { ...localSong(1), _qid: "m1", _source: from } as QueuedTrack,
        ]);
        return a.playNext({ explicit: true });
      },
    ],
    [
      "Previous",
      (s, a) => {
        s.set(historyAtom, [localSong(1)]);
        return a.playPrevious();
      },
    ],
    [
      "Previous within the source",
      (s, a) => {
        const all = [localSong(1), localSong(4)] as QueuedTrack[];
        s.set(historyAtom, []);
        s.set(playbackSourceAtom, { ...from, tracks: all });
        return a.playPrevious();
      },
    ],
    ["Play", (_s, a) => a.resumeTrack()],
    [
      "repeat-one",
      (s, a) => {
        s.set(repeatAtom, 2);
        return a.playNext();
      },
    ],
  ];
  const cases = starts.flatMap(([name, start]) => [
    { name, start, ok: true },
    { name, start, ok: false },
  ]);

  it.each(cases)(
    "leaves nothing of a deleted song: $name, started: $ok",
    async ({ start, ok }) => {
      const { store, result } = setup();
      store.set(currentTrackAtom, localSong(4));
      store.set(historyAtom, [localSong(5)]);
      const settle = await begin(() => start(store, result.current));
      await act(() => removeLocalFromPlayback(store));
      const stops = count("stop_track");

      await settle(() => (ok ? reply.resolve({}) : reply.reject(network)));

      expect(store.get(currentTrackAtom)).toBeNull();
      expect(store.get(isPlayingAtom)).toBe(false);
      expect(store.get(streamInfoAtom)).toBeNull();
      expect(hasLocalInPlayback(store)).toBe(false);
      expect(isPlaybackLoading()).toBe(false);
      expect(count("notify_track_started")).toBe(0);
      expect(count("notify_track_resumed")).toBe(0);
      expect(count("stop_track") - stops).toBe(ok ? 1 : 0);
      expect(count("play_tidal_track")).toBe(1);
    },
  );

  it.each([
    [8_000, true],
    [20_000, true],
    [20_000, false],
  ])(
    "a start that answers %i ms after the delete began (started: %s)",
    async (ms, ok) => {
      vi.useFakeTimers();
      const { store, result } = setup();
      store.set(currentTrackAtom, localSong(2));
      store.set(historyAtom, [localSong(3)]);
      let playing: Promise<unknown> = Promise.resolve();
      // Until it has reached the backend.
      await act(async () => {
        playing = result.current.playTrack(localSong(1));
        await vi.advanceTimersByTimeAsync(0);
      });
      expect(count("play_tidal_track")).toBe(1);
      let deleting: Promise<unknown> = Promise.resolve();
      act(() => {
        deleting = deleteLocalMusic(store);
      });
      await act(() => vi.advanceTimersByTimeAsync(ms));
      const stops = count("stop_track");
      await act(async () => {
        if (ok) reply.resolve({});
        else reply.reject({ kind: "Api", message: { status: 404, body: "" } });
        await playing;
      });
      await act(() => vi.advanceTimersByTimeAsync(20_000));
      expect(await deleting).toBe(true);
      expect(store.get(currentTrackAtom)).toBeNull();
      expect(store.get(isPlayingAtom)).toBe(false);
      expect(hasLocalInPlayback(store)).toBe(false);
      expect(count("notify_track_started")).toBe(0);
      expect(count("stop_track") - stops).toBe(ok ? 1 : 0);
    },
  );

  it.each([
    ["a click", (_s: Store, a: Actions) => a.playSingle(track({ id: 7 }))],
    [
      "Next",
      (s: Store, a: Actions) => {
        const online = { ...track({ id: 7 }), _qid: "x7" };
        s.set(manualQueueAtom, []);
        s.set(queueAtom, [online as QueuedTrack, localSong(1)]);
        s.set(originalQueueAtom, [online as QueuedTrack, localSong(1)]);
        return a.playNext({ explicit: true });
      },
    ],
    [
      "Previous",
      (s: Store, a: Actions) => {
        s.set(historyAtom, [localSong(5), track({ id: 7 })]);
        return a.playPrevious();
      },
    ],
  ])(
    "an online song that fails after the delete brings no local one back: %s",
    async (_name, start) => {
      const { store, result } = setup();
      store.set(currentTrackAtom, localSong(4));
      store.set(historyAtom, [localSong(5)]);
      store.set(playbackSourceAtom, {
        ...from,
        tracks: [localSong(4)] as QueuedTrack[],
      });
      const settle = await begin(() => start(store, result.current));
      await act(() => removeLocalFromPlayback(store));
      expect(store.get(currentTrackAtom)?.id).toBe(7);

      const seen: boolean[] = [];
      for (const a of [currentTrackAtom, queueAtom, historyAtom])
        store.sub(a, () =>
          queueMicrotask(() => seen.push(hasLocalInPlayback(store))),
        );
      await settle(() => reply.reject(network));
      expect(hasLocalInPlayback(store)).toBe(false);
      // The queue is saved a microtask after each change.
      expect(seen).not.toContain(true);
    },
  );

  it.each([true, false])(
    "the content filter's reset stays, for online songs too (started: %s)",
    async (ok) => {
      const { store, result } = setup();
      store.set(queueAtom, [track({ id: 7 }), track({ id: 8 })]);
      const settle = await begin(() =>
        result.current.playNext({ explicit: true }),
      );
      act(() => resetPlaybackForContentChange(store));
      const stops = count("stop_track");
      await settle(() => (ok ? reply.resolve({}) : reply.reject(network)));
      expect(store.get(currentTrackAtom)).toBeNull();
      expect(store.get(queueAtom)).toEqual([]);
      expect(store.get(isPlayingAtom)).toBe(false);
      expect(count("notify_track_started")).toBe(0);
      expect(count("stop_track") - stops).toBe(ok ? 1 : 0);
    },
  );

  const twoComponents = () => {
    const store = createStore();
    const wrapper = ({ children }: PropsWithChildren) => (
      <Provider store={store}>
        <ToastProvider>{children}</ToastProvider>
      </Provider>
    );
    const mount = () =>
      renderHook(() => usePlaybackActions(), { wrapper }).result.current;
    return { store, list: mount(), bar: mount() };
  };

  it.each([true, false])(
    "a newer play from another component is left alone (older started: %s)",
    async (ok) => {
      const { store, list, bar } = twoComponents();
      store.set(queueAtom, [track({ id: 7 })]);
      const settle = await begin(() => bar.playNext({ explicit: true }));
      playResult = () => Promise.resolve({ codec: "NEW" });
      await act(() => list.playFromSource(c[0], c, src("album", c)));
      const before = commands().length;

      await settle(() =>
        ok ? reply.resolve({ codec: "OLD" }) : reply.reject(network),
      );
      expect(store.get(currentTrackAtom)?.id).toBe(10);
      expect(store.get(isPlayingAtom)).toBe(true);
      expect(store.get(streamInfoAtom)?.codec).toBe("NEW");
      expect(ids(store.get(queueAtom))).toEqual([11, 12]);
      expect(store.get(playbackSourceAtom)?.type).toBe("album");
      expect(commands().slice(before)).toEqual([]);
    },
  );

  it("Previous pressed meanwhile is left alone", async () => {
    const { store, list, bar } = twoComponents();
    store.set(currentTrackAtom, track({ id: 6 }));
    const settle = await begin(() => list.playTrack(track({ id: 7 })));
    playResult = () => Promise.resolve({ codec: "NEW" });
    await act(() => bar.playPrevious());
    const before = commands().length;
    await settle(() => reply.resolve({ codec: "OLD" }));
    expect(store.get(currentTrackAtom)?.id).toBe(6);
    expect(store.get(streamInfoAtom)?.codec).toBe("NEW");
    expect(commands().slice(before)).toEqual([]);
  });

  it("a newer play that failed gives the starting song back, which then plays", async () => {
    const { store, list, bar } = twoComponents();
    const settle = await begin(() => bar.playTrack(track({ id: 7 })));
    playResult = () => Promise.reject(network);
    await act(() => list.playTrack(track({ id: 8 })));
    expect(store.get(currentTrackAtom)?.id).toBe(7);
    await settle(() => reply.resolve({}));
    expect(store.get(isPlayingAtom)).toBe(true);
    expect(count("stop_track")).toBe(0);
    expect(count("notify_track_started")).toBe(1);
  });

  it("a gapless advance meanwhile doesn't stop the clicked song", async () => {
    const { store, list, bar } = twoComponents();
    store.set(currentTrackAtom, track({ id: 5 }));
    const settle = await begin(() => list.playTrack(track({ id: 7 })));
    act(() => bar.advanceToTrack(track({ id: 6 }), {} as StreamInfo));
    await settle(() => reply.resolve({}));
    expect(count("stop_track")).toBe(0);
    expect(store.get(isPlayingAtom)).toBe(true);
    const started = vi
      .mocked(invoke)
      .mock.calls.filter(([cmd]) => cmd === "notify_track_started")
      .map(([, a]) => (a as { payload: { trackId: number } }).payload.trackId);
    expect(started).toEqual([6, 7]);
  });

  describe("refused by the backend", () => {
    const superseded = { kind: "Superseded" };
    const busy = { kind: "Audio", message: "device_busy" };
    const toasts = () => screen.queryAllByText(/./).map((e) => e.textContent);

    it.each(starts)("cancelled by a stop: %s", async (_name, start) => {
      const errors = vi.fn();
      window.addEventListener("playback-error", errors);
      const { store, result } = setup();
      store.set(currentTrackAtom, localSong(4));
      store.set(historyAtom, [localSong(5)]);
      store.set(isPlayingAtom, true);
      const settle = await begin(() => start(store, result.current));
      const [current, history, before] = [
        store.get(currentTrackAtom),
        store.get(historyAtom),
        commands().length,
      ];
      expect(isPlaybackLoading()).toBe(true);
      await settle(() => reply.reject(superseded));
      window.removeEventListener("playback-error", errors);

      expect(isPlaybackLoading()).toBe(false);
      expect(store.get(isPlayingAtom)).toBe(false);
      expect(store.get(currentTrackAtom)).toBe(current);
      expect(store.get(historyAtom)).toBe(history);
      expect(store.get(consecutiveFailCountAtom)).toBe(0);
      expect(commands().slice(before)).toEqual([]);
      expect(errors).not.toHaveBeenCalled();
      expect(toasts()).toEqual([]);
    });

    it("overtaken: nothing of the newer play changes", async () => {
      const { store, list, bar } = twoComponents();
      const settle = await begin(() => bar.playTrack(track({ id: 7 })));
      const newer = deferred<unknown>();
      playResult = () => newer.promise;
      let playing: Promise<unknown> = Promise.resolve();
      act(() => {
        playing = list.playTrack(track({ id: 8 }));
      });
      store.set(isPlayingAtom, true);
      await settle(() => reply.reject(superseded));
      expect(isPlaybackLoading()).toBe(true);
      expect(store.get(isPlayingAtom)).toBe(true);
      expect(store.get(currentTrackAtom)?.id).toBe(8);
      await act(async () => {
        newer.resolve({});
        await playing;
      });
      expect(isPlaybackLoading()).toBe(false);
      expect(ids(store.get(historyAtom))).toEqual([7]);
    });

    it("pressing Play while a song starts leaves the second try in charge", async () => {
      const { store, result } = setup();
      const settle = await begin(() =>
        result.current.playTrack(track({ id: 7 })),
      );
      playResult = () => Promise.resolve({});
      await act(() => result.current.resumeTrack());
      expect(store.get(isPlayingAtom)).toBe(true);
      await settle(() => reply.reject(superseded));
      expect(store.get(isPlayingAtom)).toBe(true);
      expect(count("stop_track")).toBe(0);
    });

    it.each([
      ["before", true],
      ["after", false],
    ])(
      "the song given back by a failed newer play is silent if refused %s that",
      async (_when, first) => {
        const { store, list, bar } = twoComponents();
        store.set(currentTrackAtom, track({ id: 6 }));
        const settle = await begin(() => bar.playTrack(track({ id: 7 })));
        const newer = deferred<unknown>();
        playResult = () => newer.promise;
        let playing: Promise<unknown> = Promise.resolve();
        act(() => {
          playing = list.playTrack(track({ id: 8 }));
        });
        const fail = () =>
          act(async () => {
            newer.reject(network);
            await playing;
          });
        if (!first) await fail();
        await settle(() => reply.reject(superseded));
        if (first) await fail();
        // Song 6 would sound on while 7 is shown.
        expect(count("stop_track")).toBe(1);
        expect(store.get(currentTrackAtom)?.id).toBe(7);
        expect(store.get(isPlayingAtom)).toBe(false);
        expect(isPlaybackLoading()).toBe(false);
      },
    );

    describe("waiting for a busy device", () => {
      beforeEach(() => {
        vi.useFakeTimers();
        playResult = (args) =>
          args?.trackId === 7
            ? Promise.reject(busy)
            : Promise.resolve({ codec: "NEW" });
      });
      const plays = () =>
        vi
          .mocked(invoke)
          .mock.calls.filter(([cmd]) => cmd === "play_tidal_track")
          .map(([, a]) => (a as { trackId: number }).trackId);

      it("keeps trying while nothing else happens", async () => {
        const { store, result } = setup();
        act(() => void result.current.playTrack(track({ id: 7 })));
        await act(() => vi.advanceTimersByTimeAsync(1100));
        expect(plays()).toEqual([7, 7, 7]);
        playResult = () => Promise.resolve({});
        await act(() => vi.advanceTimersByTimeAsync(500));
        expect(store.get(isPlayingAtom)).toBe(true);
      });

      it("a newer play ends it", async () => {
        const { store, list, bar } = twoComponents();
        act(() => void bar.playTrack(track({ id: 7 })));
        await act(() => vi.advanceTimersByTimeAsync(600));
        await act(() => list.playTrack(track({ id: 8 })));
        await act(() => vi.advanceTimersByTimeAsync(6000));
        expect(plays()).toEqual([7, 7, 8]);
        expect(store.get(currentTrackAtom)?.id).toBe(8);
        expect(store.get(isPlayingAtom)).toBe(true);
        expect(store.get(streamInfoAtom)?.codec).toBe("NEW");
      });

      it("an overtaken play that finds the device busy says nothing", async () => {
        const { store, list, bar } = twoComponents();
        playResult = (args) =>
          args?.trackId === 7 ? reply.promise : Promise.resolve({});
        act(() => void bar.playTrack(track({ id: 7 })));
        await act(() => list.playTrack(track({ id: 8 })));
        await act(async () => reply.reject(busy));
        await act(() => vi.advanceTimersByTimeAsync(6000));
        expect(plays()).toEqual([7, 8]);
        expect(store.get(isPlayingAtom)).toBe(true);
        expect(toasts()).toEqual([]);
      });

      it.each<[string, (s: Store, a: Actions) => unknown]>([
        ["a stop", () => stopTrack()],
        ["the content filter's reset", (s) => resetPlaybackForContentChange(s)],
        ["signing out", (s) => s.set(currentTrackAtom, null)],
        ["Next at the end of the queue", (_s, a) => a.playNext()],
        [
          "a video",
          (s) => startVideoSession(s, { id: 9 }).catch(() => undefined),
        ],
      ])("%s ends it", async (_name, stop) => {
        const { store, list, bar } = twoComponents();
        store.set(autoplayAtom, false);
        act(() => void bar.playTrack(track({ id: 7 })));
        await act(() => vi.advanceTimersByTimeAsync(600));
        await act(async () => void (await stop(store, list)));
        await act(() => vi.advanceTimersByTimeAsync(6000));
        expect(plays()).toEqual([7, 7]);
        expect(isPlaybackLoading()).toBe(false);
        expect(store.get(isPlayingAtom)).toBe(false);
      });
    });
  });

  it("a queued video ends the loading of the song it replaces", async () => {
    const { list, bar } = twoComponents();
    const settle = await begin(() => bar.playTrack(track({ id: 7 })));
    expect(isPlaybackLoading()).toBe(true);
    await act(() =>
      list.playTrack(track({ id: 9, itemType: "video" } as Partial<Track>)),
    );
    expect(isPlaybackLoading()).toBe(false);
    await settle(() => reply.resolve({}));
  });

  it("a new object for the same song changes nothing", async () => {
    const { store, result } = setup();
    const settle = await begin(() =>
      result.current.playTrack(track({ id: 7 })),
    );
    act(() => store.set(currentTrackAtom, (t) => t && { ...t, title: "New" }));
    await settle(() => reply.resolve({}));
    expect(store.get(isPlayingAtom)).toBe(true);
    expect(count("stop_track")).toBe(0);
    expect(count("notify_track_started")).toBe(1);
  });
});

describe("a play that waited for a busy device", () => {
  const onRearm = vi.fn();

  beforeEach(() => {
    cleanup();
    localStorage.clear();
    onRearm.mockClear();
    vi.useFakeTimers();
    window.addEventListener(GAPLESS_REARM_EVENT, onRearm);
  });

  afterEach(() => {
    window.removeEventListener(GAPLESS_REARM_EVENT, onRearm);
    vi.useRealTimers();
    playResult = () => Promise.resolve({});
  });

  it("asks to arm the next track again once it succeeds", async () => {
    const { store, result } = setup();
    let calls = 0;
    playResult = () => {
      calls += 1;
      return calls === 1
        ? Promise.reject({ kind: "Audio", message: "device_busy" })
        : Promise.resolve({});
    };
    await act(async () => {
      const play = result.current.playTrack(track());
      await vi.advanceTimersByTimeAsync(499);
      expect(onRearm).not.toHaveBeenCalled();
      await vi.advanceTimersByTimeAsync(1);
      await play;
    });
    expect(calls).toBe(2);
    expect(store.get(isPlayingAtom)).toBe(true);
    expect(onRearm).toHaveBeenCalledTimes(1);
  });

  it("asks for nothing when the first attempt succeeds", async () => {
    const { result } = setup();
    playResult = () => Promise.resolve({});
    await act(async () => {
      await result.current.playTrack(track());
    });
    expect(onRearm).not.toHaveBeenCalled();
  });
});

describe("a click while the next track is armed", () => {
  let events: string[] = [];
  const onRearm = () => events.push("rearm");

  beforeEach(() => {
    cleanup();
    localStorage.clear();
    events = [];
    vi.mocked(invoke).mockClear();
    playResult = async () => {
      events.push("played");
      return {};
    };
    window.addEventListener(GAPLESS_REARM_EVENT, onRearm);
  });

  afterEach(() => {
    window.removeEventListener(GAPLESS_REARM_EVENT, onRearm);
    playResult = () => Promise.resolve({});
  });

  const slotCommands = () =>
    vi
      .mocked(invoke)
      .mock.calls.map(([cmd]) => cmd)
      .filter(
        (cmd) => cmd === "clear_next_track" || cmd === "play_tidal_track",
      );

  it.each([
    ["exclusive", exclusiveModeAtom],
    ["bit-perfect", bitPerfectAtom],
  ])("%s: disarms it before the play, re-arms after", async (_, modeAtom) => {
    const { store, result } = setup();
    store.set(modeAtom, true);
    await act(() => result.current.playSingle(track({ id: 3 })));
    expect(slotCommands()).toEqual(["clear_next_track", "play_tidal_track"]);
    expect(events).toEqual(["played", "rearm"]);
  });

  it("exclusive: re-arms when the clicked track fails, the old one back", async () => {
    const { store, result } = setup();
    store.set(exclusiveModeAtom, true);
    store.set(currentTrackAtom, track({ id: 1 }));
    playResult = async () => {
      events.push("failed");
      throw { kind: "Api", message: { status: 404, body: "" } };
    };
    let currentAtRearm: number | undefined;
    const readCurrent = () => {
      currentAtRearm = store.get(currentTrackAtom)?.id;
    };
    window.addEventListener(GAPLESS_REARM_EVENT, readCurrent);
    await act(() => result.current.playTrack(track({ id: 3 })));
    window.removeEventListener(GAPLESS_REARM_EVENT, readCurrent);
    expect(slotCommands()).toEqual(["clear_next_track", "play_tidal_track"]);
    expect(events).toEqual(["failed", "rearm"]);
    expect(currentAtRearm).toBe(1);
  });

  it("normal mode: a failing play re-arms nothing", async () => {
    const { result } = setup();
    playResult = () =>
      Promise.reject({ kind: "Api", message: { status: 404, body: "" } });
    await act(() => result.current.playTrack(track({ id: 3 })));
    expect(slotCommands()).toEqual(["play_tidal_track"]);
    expect(events).toEqual([]);
  });

  it("exclusive: plays even if the disarm fails", async () => {
    const { store, result } = setup();
    store.set(exclusiveModeAtom, true);
    vi.mocked(invoke).mockImplementationOnce(() => Promise.reject("busy"));
    await act(() => result.current.playTrack(track({ id: 3 })));
    expect(slotCommands()).toEqual(["clear_next_track", "play_tidal_track"]);
    expect(store.get(currentTrackAtom)?.id).toBe(3);
  });

  it("exclusive: keeps the clicked title when the join came just before", async () => {
    const { store, result } = setup();
    store.set(exclusiveModeAtom, true);
    store.set(currentTrackAtom, track({ id: 1 }));
    vi.mocked(invoke).mockImplementationOnce(async () => {
      result.current.advanceToTrack(track({ id: 2 }), {} as never);
    });
    await act(() => result.current.playTrack(track({ id: 3 })));
    expect(slotCommands()[0]).toBe("clear_next_track");
    expect(store.get(currentTrackAtom)?.id).toBe(3);
    expect(vi.mocked(invoke)).toHaveBeenCalledWith("notify_track_started", {
      payload: expect.objectContaining({ trackId: 3 }),
    });
  });

  it("a local song in normal mode: disarms it before the play, re-arms after", async () => {
    const { result } = setup();
    await act(() => result.current.playTrack(localSong(3)));
    expect(slotCommands()).toEqual(["clear_next_track", "play_tidal_track"]);
    expect(events).toEqual(["played", "rearm"]);
  });

  it("a local song that fails in normal mode: re-arms, the old one back", async () => {
    const { store, result } = setup();
    store.set(currentTrackAtom, track({ id: 1 }));
    playResult = async () => {
      events.push("failed");
      throw { kind: "Api", message: { status: 404, body: "" } };
    };
    let currentAtRearm: number | undefined;
    const readCurrent = () => {
      currentAtRearm = store.get(currentTrackAtom)?.id;
    };
    window.addEventListener(GAPLESS_REARM_EVENT, readCurrent);
    await act(() => result.current.playTrack(localSong(3)));
    window.removeEventListener(GAPLESS_REARM_EVENT, readCurrent);
    expect(slotCommands()).toEqual(["clear_next_track", "play_tidal_track"]);
    expect(events).toEqual(["failed", "rearm"]);
    expect(currentAtRearm).toBe(1);
  });

  it("arms nothing while a local song starts, and its next one after", async () => {
    const { store, result } = setup();
    store.set(currentTrackAtom, track({ id: 1 }));
    store.set(queueAtom, [localSong(4)]);
    const reply = deferred<unknown>();
    playResult = () => reply.promise;
    let nextAtRearm: number | undefined;
    const readNext = () => {
      nextAtRearm = result.current.predictNextTrack()?.id;
    };
    window.addEventListener(GAPLESS_REARM_EVENT, readNext);
    let done: Promise<unknown> = Promise.resolve();
    await act(async () => {
      done = result.current.playTrack(localSong(3));
      await vi.waitFor(() =>
        expect(slotCommands()).toContain("play_tidal_track"),
      );
    });
    expect(store.get(currentTrackAtom)?.id).toBe(localSong(3).id);
    expect(result.current.predictNextTrack()).toBeNull();
    await act(async () => {
      reply.resolve({});
      await done;
    });
    window.removeEventListener(GAPLESS_REARM_EVENT, readNext);
    expect(nextAtRearm).toBe(localSong(4).id);
  });

  it("an online song still arms its next one while it starts", async () => {
    const { store, result } = setup();
    store.set(queueAtom, [track({ id: 4 })]);
    const reply = deferred<unknown>();
    playResult = () => reply.promise;
    let done: Promise<unknown> = Promise.resolve();
    await act(async () => {
      done = result.current.playTrack(track({ id: 3 }));
      await vi.waitFor(() =>
        expect(slotCommands()).toContain("play_tidal_track"),
      );
    });
    expect(result.current.predictNextTrack()?.id).toBe(4);
    await act(async () => {
      reply.resolve({});
      await done;
    });
  });

  it("normal mode: neither disarms nor re-arms", async () => {
    const { result } = setup();
    await act(() => result.current.playTrack(track({ id: 3 })));
    expect(slotCommands()).toEqual(["play_tidal_track"]);
    expect(events).toEqual(["played"]);
  });
});
