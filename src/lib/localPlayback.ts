import { invoke } from "@tauri-apps/api/core";
import type { createStore } from "jotai";
import { getLocalTracks } from "../api/local";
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
import type {
  LocalLibrary,
  PlaybackSnapshot,
  PlaybackSource,
  QueuedTrack,
  Track,
} from "../types";
import { isLocalId, isLocalTrack } from "./localTracks";
import { clearResumePoint, currentResumePoint } from "./playbackPosition";
import { stopTrack } from "./stopTrack";

type Store = ReturnType<typeof createStore>;

export const PLAYBACK_STATE_KEY = "sone.playback-state.v1";
export const MAX_HISTORY_TRACKS = 500;

/** Where a track was played from, for Previous. Never saved. */
export type RuntimeTrackFields = {
  _playingFrom?: unknown;
  _contextFrom?: unknown;
};

type SavedSource = PlaybackSnapshot["playbackSource"];

const LOCAL_SOURCE_TYPES = new Set(["local", "local-album"]);

const isLocalSource = (source: unknown): boolean =>
  LOCAL_SOURCE_TYPES.has((source as PlaybackSource | null)?.type ?? "");

/** The library fills in the rest of a local song on restore. */
export function slimForPersistence(t: Track): Track {
  if (!isLocalTrack(t)) return t;
  const { id, _qid, _source } = t as QueuedTrack;
  const slim: Partial<QueuedTrack> = { id, title: "", duration: 0 };
  if (_qid) slim._qid = _qid;
  if (_source) slim._source = _source;
  return slim as Track;
}

function forPersistence(track: Track): Track {
  const saved = { ...slimForPersistence(track) } as Track & RuntimeTrackFields;
  delete saved._playingFrom;
  delete saved._contextFrom;
  return saved;
}

export function buildPlaybackSnapshot(store: Store): string {
  const currentTrack = store.get(currentTrackAtom);
  const originalQueue = store.get(originalQueueAtom);
  const savedSource = (source: PlaybackSource | null) =>
    source && { ...source, tracks: source.tracks.map(forPersistence) };

  const snapshot: PlaybackSnapshot = {
    currentTrack: currentTrack && forPersistence(currentTrack),
    queue: store.get(queueAtom).map(forPersistence),
    history: store
      .get(historyAtom)
      .slice(-MAX_HISTORY_TRACKS)
      .map(forPersistence),
    manualQueue: store.get(manualQueueAtom).map(forPersistence),
    originalQueue: originalQueue && originalQueue.map(forPersistence),
    playbackSource: savedSource(store.get(playbackSourceAtom)),
    contextSource: savedSource(store.get(contextSourceAtom)),
  };
  return JSON.stringify(snapshot);
}

/** Of a saved snapshot, which can hold anything. */
const isSavedLocal = (t: Track | null | undefined): t is Track =>
  typeof t?.id === "number" && isLocalTrack(t);

/** Fills in the local songs of a saved snapshot. Those the library doesn't know are dropped. */
export async function rehydrateSnapshot(raw: string): Promise<string> {
  const saved = JSON.parse(raw) as Partial<PlaybackSnapshot> | null;
  const ids = new Set(
    [
      [saved?.currentTrack],
      saved?.queue,
      saved?.manualQueue,
      saved?.history,
      saved?.originalQueue,
      saved?.playbackSource?.tracks,
      saved?.contextSource?.tracks,
    ]
      .flatMap((tracks) => (Array.isArray(tracks) ? tracks : []))
      .filter(isSavedLocal)
      .map((t) => t.id),
  );
  if (!saved || ids.size === 0) return raw;

  const known = await getLocalTracks([...ids]).catch((err) => {
    console.error("Failed to look up the local songs of the queue:", err);
    return [];
  });
  const songs = new Map(known.map((song) => [song.id, song]));

  const fill = <T>(tracks: T): T => {
    if (!Array.isArray(tracks)) return tracks;
    return tracks.flatMap((t) => {
      if (!isSavedLocal(t)) return [t];
      const song = songs.get(t.id);
      const { _qid, _source } = t as QueuedTrack;
      return song ? [{ ...song, _qid, _source }] : [];
    }) as T;
  };
  const fillSource = (source: SavedSource): SavedSource => {
    if (!source) return source;
    const tracks = fill(source.tracks);
    const lostAll = source.tracks?.length > 0 && tracks.length === 0;
    return lostAll && isLocalSource(source) ? null : { ...source, tracks };
  };

  return JSON.stringify({
    ...saved,
    currentTrack: fill([saved.currentTrack])[0] ?? null,
    queue: fill(saved.queue),
    manualQueue: fill(saved.manualQueue),
    history: fill(saved.history),
    originalQueue: fill(saved.originalQueue),
    playbackSource: fillSource(saved.playbackSource),
    contextSource: fillSource(saved.contextSource),
  });
}

/** Lets every local song in playback be available exactly when the library can reach it. */
export async function followLocalLibrary(
  store: Store,
  library: LocalLibrary,
): Promise<void> {
  // Changed in place: a new playing track would restart its position, and
  // tracks keep the sources they were played from, for Previous.
  const inPlace = () => {
    const current = store.get(currentTrackAtom);
    const playing = current ? [current] : [];
    const played: (Track & RuntimeTrackFields)[] = [
      ...playing,
      ...store.get(historyAtom),
    ];
    const sources = new Set([
      store.get(playbackSourceAtom),
      store.get(contextSourceAtom),
      ...played.flatMap((t) => [t._playingFrom, t._contextFrom]),
    ]) as Set<PlaybackSource | null | undefined>;
    return [...playing, ...[...sources].flatMap((s) => s?.tracks ?? [])];
  };
  const songs = [
    ...inPlace(),
    ...store.get(queueAtom),
    ...store.get(manualQueueAtom),
    ...store.get(historyAtom),
    ...(store.get(originalQueueAtom) ?? []),
  ].filter(isLocalTrack);
  if (songs.length === 0) return;

  const isReady = (t: Track) => t.streamReady !== false;
  const reachable = new Map(library.songs.map((t) => [t.id, isReady(t)]));
  // The library lists only songs it can reach; the rest are away or unknown.
  const missing = new Set(
    songs.filter((t) => isReady(t) && !reachable.has(t.id)).map((t) => t.id),
  );
  if (missing.size > 0) {
    const known = await getLocalTracks([...missing]).catch((err) => {
      console.error("Failed to look up the local songs of the queue:", err);
      return [];
    });
    for (const t of known) reachable.set(t.id, isReady(t));
  }

  const isOutdated = (t: Track) =>
    isLocalTrack(t) &&
    reachable.has(t.id) &&
    reachable.get(t.id) !== isReady(t);
  const updated = (tracks: Track[]): Track[] =>
    tracks.some(isOutdated)
      ? tracks.map((t) =>
          isOutdated(t) ? { ...t, streamReady: reachable.get(t.id) } : t,
        )
      : tracks;

  for (const t of inPlace())
    if (isOutdated(t)) t.streamReady = reachable.get(t.id);
  store.set(queueAtom, updated);
  store.set(manualQueueAtom, updated);
  store.set(historyAtom, updated);
  store.set(originalQueueAtom, (tracks) => tracks && updated(tracks));
}

/** In place: setting the playing track anew would restart its position. */
function forgetLocalSources(track: Track) {
  const t = track as Partial<QueuedTrack> & RuntimeTrackFields;
  if (isLocalSource(t._playingFrom)) t._playingFrom = null;
  if (isLocalSource(t._contextFrom)) t._contextFrom = null;
  if (isLocalSource(t._source)) delete t._source;
}

/** Whether `removeLocalFromPlayback` has anything to remove. */
export function hasLocalInPlayback(store: Store): boolean {
  const sources = [store.get(playbackSourceAtom), store.get(contextSourceAtom)];
  const tracks = [
    store.get(currentTrackAtom),
    ...store.get(queueAtom),
    ...store.get(manualQueueAtom),
    ...store.get(historyAtom),
    ...(store.get(originalQueueAtom) ?? []),
    ...sources.flatMap((source) => source?.tracks ?? []),
  ] as ((Partial<QueuedTrack> & RuntimeTrackFields) | null)[];
  return (
    sources.some(isLocalSource) ||
    tracks.some(
      (t) =>
        isLocalId(t?.id) ||
        [t?._source, t?._playingFrom, t?._contextFrom].some(isLocalSource),
    )
  );
}

let removals = 0;

/** Counts `removeLocalFromPlayback`, to tell that a state kept from before is out of date. */
export const localRemovals = (): number => removals;

/** Stops a playing local song and takes local songs out of the queue and history. */
export async function removeLocalFromPlayback(store: Store): Promise<void> {
  removals++;
  const current = store.get(currentTrackAtom);
  const next = store.get(manualQueueAtom)[0] ?? store.get(queueAtom)[0];
  const isPlayingLocal = isLocalTrack(current);

  const withoutLocal = <T extends Track>(tracks: T[]): T[] => {
    const online = tracks.filter((t) => !isLocalTrack(t));
    online.forEach(forgetLocalSources);
    return online;
  };
  const onlineSource = (source: PlaybackSource | null) =>
    !source || isLocalSource(source)
      ? null
      : { ...source, tracks: withoutLocal(source.tracks) };

  if (isPlayingLocal) {
    store.set(currentTrackAtom, null);
    store.set(isPlayingAtom, false);
    store.set(streamInfoAtom, null);
  } else if (current) {
    forgetLocalSources(current);
  }
  store.set(queueAtom, withoutLocal);
  store.set(manualQueueAtom, withoutLocal);
  store.set(historyAtom, withoutLocal);
  store.set(originalQueueAtom, (tracks) => tracks && withoutLocal(tracks));
  store.set(playbackSourceAtom, onlineSource);
  store.set(contextSourceAtom, onlineSource);
  if (isLocalId(currentResumePoint()?.trackId)) clearResumePoint();

  // An open video has stopped it, and stopping again would report the video as stopped.
  if (isPlayingLocal && !store.get(currentVideoAtom)) await stopTrack();
  if (isPlayingLocal || isLocalTrack(next)) {
    await invoke("clear_next_track").catch(() => {});
    window.dispatchEvent(new Event(GAPLESS_REARM_EVENT));
  }
}
