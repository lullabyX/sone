/**
 * usePlaybackActions — stable action callbacks that NEVER cause re-renders.
 *
 * Uses Jotai's store.get()/store.set() directly instead of useAtom(),
 * so calling components do NOT subscribe to any playback atoms.
 *
 * Use this in components that only need to trigger playback actions
 * (play, pause, queue, etc.) but don't need to read playback state.
 */

import { useCallback, useRef } from "react";
import { useStore } from "jotai";
import { invoke } from "@tauri-apps/api/core";
import {
  isPlayingAtom,
  currentTrackAtom,
  volumeAtom,
  queueAtom,
  historyAtom,
  streamInfoAtom,
  autoplayAtom,
  useTrackGainAtom,
  manualQueueAtom,
  originalQueueAtom,
  playbackSourceAtom,
  contextSourceAtom,
  shuffleAtom,
  repeatAtom,
  bitPerfectAtom,
  exclusiveModeAtom,
  volumeNormalizationAtom,
  bitPerfectPreviousStateAtom,
  consecutiveFailCountAtom,
  userPausedAtom,
  queueEpochAtom,
  isVolumeLocked,
} from "../atoms/playback";
import {
  currentVideoAtom,
  videoStreamAtom,
  videoPlayingAtom,
  videoExpandedAtom,
} from "../atoms/video";
import { tvVolumeLockedPingAtom } from "../atoms/tv";
import { getMixItems, checkNetworkError } from "../api/tidal";
import { useToast } from "../contexts/ToastContext";
import i18n from "../i18n";
import { stampQid, stampQids, ensureQid } from "../lib/qid";
import {
  notifySeek,
  getInterpolatedPosition,
  isPlaybackLoading,
  markPlaybackLoading,
  clearResumePoint,
  peekResumePoint,
  moveResumePoint,
  audioErrorCount,
  currentResumePoint,
} from "../lib/playbackPosition";
import { GAPLESS_REARM_EVENT } from "./useGaplessPrefetch";
import {
  isRateLimitedError,
  isTrackUnavailable,
  isUnplayableError,
  retryAfterSecs,
} from "../lib/trackAvailability";
import {
  getProxyBlockedReason,
  isNetworkError,
  isSupersededError,
  isUserError,
  safeErrorMessage,
} from "../lib/errorUtils";
import {
  blockedMessage,
  contentBlockReason,
  isContentBlocked,
  readContentPrefs,
} from "../lib/contentFilter";
import { pickGaplessNext } from "../lib/gaplessPredict";
import { localRemovals, removeLocalFromPlayback } from "../lib/localPlayback";
import { isLocalTrack } from "../lib/localTracks";
import { stopCount, stopTrack } from "../lib/stopTrack";
import { startVideoSession } from "../lib/videoSession";
import { videoElementRef } from "../lib/videoElement";
import type {
  Track,
  StreamInfo,
  ManualTrackSource,
  QueuedTrack,
  PlaybackSource,
  RadioOf,
} from "../types";
import { getTidalImageUrl } from "../types";
import { preloadImage } from "../components/TidalImage";
import {
  getTrackArtistDisplay,
  getTrackPrimaryArtist,
  UNKNOWN_ARTIST,
} from "../utils/itemHelpers";

type PlayResult =
  | { ok: true }
  | {
      ok: false;
      /** `blocked` is deliberately NOT `unplayable`: the track is fine, egress
       *  is refused, and every following track would fail identically. It must
       *  never reach the skip drain. `filtered`: refused by the explicit/AI
       *  content setting; also never skip-drained. */
      reason:
        | "network"
        | "unplayable"
        | "transient"
        | "rate-limited"
        | "blocked"
        | "filtered"
        /** Overtaken while it was starting: its track must not be queued again. */
        | "superseded";
    };

export const MAX_CONSECUTIVE_PLAY_FAILS = 3;

/** Normalize a raw track-like object into a proper Track.
 *  Handles the artist/artists mismatch from different API endpoints. */
function normalizeTrack(raw: any): Track {
  const track = { ...raw } as Track;
  if (!track.artist && raw.artists?.[0]) {
    track.artist = raw.artists[0];
  }
  return track;
}

/** Build the notify_track_started payload. Centralized so all call sites send the
 *  same fields — notably both `artist` (combined, for ListenBrainz) and
 *  `artistPrimary` (single primary, for Last.fm/Libre.fm). */
export function buildTrackStartedPayload(
  track: Track,
  chosenByUser: boolean,
  source: PlaybackSource | null,
) {
  const { local } = track;
  return {
    artist: getTrackArtistDisplay(track, UNKNOWN_ARTIST),
    artistPrimary: local?.mainArtist ?? getTrackPrimaryArtist(track),
    title: track.title,
    album: track.album?.title || null,
    albumArtist: local?.albumArtist ?? null,
    durationSecs: track.duration || 0,
    trackNumber: track.trackNumber || null,
    chosenByUser,
    isrc: track.isrc || null,
    trackId: track.id || null,
    // Container the play started from, for TIDAL play-reporting attribution.
    sourceType: source?.type ?? null,
    sourceId: source != null ? String(source.id) : null,
    ...(local && {
      recordingMbid: local.recordingMbid ?? null,
      scrobble: local.tagged,
    }),
  };
}

/** Safely extract a human-readable message from a SoneError (or any thrown value). */
function extractPlaybackError(error: unknown): string {
  if (!error) return i18n.t("common:playbackFailed");
  let parsed: any = error;
  if (typeof error === "string") {
    try {
      parsed = JSON.parse(error);
    } catch {
      return error;
    }
  }
  // `message` is an object for both Api and ProxyBlocked; only the latter has a
  // reason worth showing verbatim, and it is the whole explanation.
  const blocked = getProxyBlockedReason(parsed);
  if (blocked) return blocked;
  if (isUserError(parsed))
    return safeErrorMessage(parsed, i18n.t("common:playbackFailed"));
  const msg = parsed?.message;
  return typeof msg === "string" ? msg : i18n.t("common:playbackFailed");
}

/** Check if an error is a device_busy error from exclusive ALSA mode. */
function isDeviceBusy(error: unknown): boolean {
  return extractPlaybackError(error) === "device_busy";
}

function fisherYatesShuffle<T>(arr: T[]): T[] {
  const a = [...arr];
  for (let i = a.length - 1; i > 0; i--) {
    const j = Math.floor(Math.random() * (i + 1));
    [a[i], a[j]] = [a[j], a[i]];
  }
  return a;
}

const DEVICE_RETRY_DELAY = 500;
const DEVICE_MAX_RETRIES = 10;
const MAX_HISTORY_TRACKS = 500;
const PLAY_REENTRY_GUARD_MS = 250;
// Play/Shuffle on an artist keeps the manual queue; on any other collection it clears it.
const MANUAL_QUEUE_KEEPING_SOURCES = new Set(["artist", "artist-tracks"]);

// Module-level because the hook has many instances but the backend cooldown is
// global: a play from any of them must cancel a resume armed by another.
let pendingResumeTimer: ReturnType<typeof setTimeout> | null = null;

export function cancelPendingResume() {
  if (pendingResumeTimer !== null) {
    clearTimeout(pendingResumeTimer);
    pendingResumeTimer = null;
  }
}

// Module-level for the same reason: a play started by one instance overtakes
// those still starting in the others.
let newestStart = 0;

const isSameEntry = (a: Track, b: Track) =>
  (a._qid ?? a.id) === (b._qid ?? b.id);

/** Whether a play may still act on its reply. Not when a newer one took over, nor when playback
 *  was cleared meanwhile (local data deleted, logout, content filter), which stops it. After a
 *  gapless advance it may: that isn't a newer play. */
function isStartWanted(
  store: ReturnType<typeof useStore>,
  start: number,
  track: Track,
  hasStarted: boolean,
): boolean {
  const current = store.get(currentTrackAtom);
  if (current) return start === newestStart || isSameEntry(current, track);
  markPlaybackLoading(false);
  if (hasStarted) void stopTrack();
  return false;
}

// Counts what is sent to the backend, a resume and a repeat too: it lets only
// the newest of these play.
let newestRequest = 0;

/** The newest one, until its reply. */
let startingRequest: number | null = null;

/** Clicks that are taking the armed next song away before they start. */
let disarming = 0;

/** Unlike the loading gate, neither a seek nor a gapless advance changes this. */
export const isPlayStarting = (): boolean =>
  startingRequest !== null || disarming > 0;

/** The last song that was overtaken before it could sound. */
let overtaken: Track | null = null;

/** When a newer play failed and gave back a song it had overtaken, that one never started and the
 *  song from before both is still playing. */
async function silenceOlderSong(store: ReturnType<typeof useStore>) {
  const current = store.get(currentTrackAtom);
  if (!current || !overtaken || !isSameEntry(current, overtaken)) return;
  if (isPlaybackLoading() || store.get(isPlayingAtom)) return;
  overtaken = null;
  await stopTrack();
}

/** Invoke play_tidal_track with automatic device-busy retry.
 *  When PipeWire holds the ALSA device after pipeline teardown, this retries
 *  with 500ms delays (up to 5s) while keeping the UI responsive.
 *  `null` when something newer or a stop came first: the caller has nothing left to do. */
async function invokePlayWithRetry(
  store: ReturnType<typeof useStore>,
  track: Track,
  onFirstRetry: () => void,
  startSecs?: number,
): Promise<StreamInfo | null> {
  const request = ++newestRequest;
  startingRequest = request;
  const stops = stopCount();
  const useTrackGain = store.get(useTrackGainAtom);
  const giveUp = () => {
    if (request === newestRequest) {
      markPlaybackLoading(false);
      store.set(isPlayingAtom, false);
    } else {
      overtaken = track;
      void silenceOlderSong(store);
    }
    return null;
  };
  // The backend would take a retry for the newest play.
  const mayRetry = () =>
    request === newestRequest &&
    stops === stopCount() &&
    store.get(currentTrackAtom) !== null;

  try {
    for (let attempt = 0; attempt <= DEVICE_MAX_RETRIES; attempt++) {
      try {
        const before = currentResumePoint();
        const info = await invoke<StreamInfo>("play_tidal_track", {
          trackId: track.id,
          useTrackGain,
          startSecs: startSecs ?? null,
        });
        overtaken = null;
        // Changed meanwhile: an error that beat the reply set one for this very
        // play, or a seek moved it, which the caller applies.
        if (currentResumePoint() === before) clearResumePoint();
        // Nothing was playing during the wait, so the backend ignored the arm
        // that followed the track change.
        if (attempt > 0) window.dispatchEvent(new Event(GAPLESS_REARM_EVENT));
        return info;
      } catch (err: unknown) {
        if (isSupersededError(err)) return giveUp();
        if (isDeviceBusy(err) && attempt < DEVICE_MAX_RETRIES) {
          if (!mayRetry()) return giveUp();
          if (attempt === 0) onFirstRetry();
          await new Promise((r) => setTimeout(r, DEVICE_RETRY_DELAY));
          if (!mayRetry()) return giveUp();
          continue;
        }
        throw err;
      }
    }
    throw new Error("device_busy"); // unreachable
  } finally {
    if (startingRequest === request) startingRequest = null;
  }
}

export function usePlaybackActions() {
  const store = useStore();
  const { showToast } = useToast();

  const playGenerationRef = useRef(0);
  const autoplayIdsRef = useRef(new Set<number>());
  const playNextLockRef = useRef(false);
  const lastPlayInvokeRef = useRef(0);
  const playNextRef = useRef<
    | ((opts?: { explicit?: boolean; contextFirst?: boolean }) => Promise<void>)
    | null
  >(null);
  const playTrackRef = useRef<
    | ((
        track: Track,
        opts?: {
          chosenByUser?: boolean;
          retryOnRateLimit?: boolean;
          contextFirst?: boolean;
        },
      ) => Promise<PlayResult>)
    | null
  >(null);

  // Toast the cooldown and schedule one automatic retry once it lapses: of
  // `retryTrack` when given, otherwise a playNext().
  const scheduleRateLimitResume = useCallback(
    (
      error: unknown,
      retryTrack?: Track,
      retryOpts?: { contextFirst?: boolean },
    ) => {
      // The backend cooldown is a deadline, not a duration; add a second so the
      // retry lands after it rather than exactly on it.
      const wait = (retryAfterSecs(error) ?? 5) + 1;
      showToast(i18n.t("menus:playback.resumingIn", { seconds: wait }), "info");
      const gen = playGenerationRef.current;
      cancelPendingResume();
      pendingResumeTimer = setTimeout(() => {
        pendingResumeTimer = null;
        if (gen !== playGenerationRef.current) return;
        if (store.get(userPausedAtom)) return;
        if (store.get(currentVideoAtom)) return;
        if (!retryTrack) {
          void playNextRef.current?.();
          return;
        }
        if (playNextLockRef.current) return;
        playNextLockRef.current = true;
        void (async () => {
          let unplayable = false;
          try {
            const result = await playTrackRef.current?.(retryTrack, {
              chosenByUser: true,
              retryOnRateLimit: true,
              contextFirst: retryOpts?.contextFirst,
            });
            unplayable = result?.ok === false && result.reason === "unplayable";
          } finally {
            playNextLockRef.current = false;
          }
          if (unplayable && retryOpts?.contextFirst)
            await playNextRef.current?.({ explicit: true, contextFirst: true });
        })();
      }, wait * 1000);
    },
    [store, showToast],
  );

  // Put a track back at the queue head so the rate-limit resume (a playNext)
  // replays it instead of skipping to the one after it.
  const requeueHead = useCallback(
    (track: Track) => {
      const stamped = ensureQid(normalizeTrack(track));
      store.set(queueAtom, [stamped, ...store.get(queueAtom)]);
      const orig = store.get(originalQueueAtom);
      if (orig) store.set(originalQueueAtom, [stamped, ...orig]);
    },
    [store],
  );

  const playTrack = useCallback(
    async (
      track: Track,
      opts?: {
        chosenByUser?: boolean;
        skipHistoryPush?: boolean;
        /** When true, the catch block does NOT toast for unplayable errors —
         *  the caller (the skip-loop in playNext) handles user feedback itself. */
        suppressUnplayableToast?: boolean;
        /** On a 429, stop the old track and retry this one once the cooldown
         *  lapses, instead of resuming with playNext(). */
        retryOnRateLimit?: boolean;
        /** With retryOnRateLimit: a retried track that turns out dead advances
         *  within its own collection, as the clicked-into-a-collection callers do. */
        contextFirst?: boolean;
      },
    ): Promise<PlayResult> => {
      const blocked = contentBlockReason(track, readContentPrefs(store));
      if (blocked) {
        showToast(blockedMessage(blocked), "info");
        return { ok: false, reason: "filtered" };
      }
      // Swallow rapid re-entry (e.g. user double-clicks a track row).
      // Two play_tidal_track calls in quick succession cause overlapping
      // pipeline init and audible glitches.
      const now = Date.now();
      if (now - lastPlayInvokeRef.current < PLAY_REENTRY_GUARD_MS) {
        return { ok: false, reason: "transient" };
      }
      lastPlayInvokeRef.current = now;
      cancelPendingResume();
      // VIDEO queue item → render in the <video> player; keep it in the queue so
      // prev/next/history work uniformly. Do NOT touch the audio pipeline beyond stop.
      if (track.itemType === "video") {
        // Cancels a pending rate-limit retry, and a song still loading, which
        // then doesn't clear its load gate.
        ++playGenerationRef.current;
        ++newestStart;
        markPlaybackLoading(false);
        store.set(userPausedAtom, false);
        const v = ensureQid(normalizeTrack(track));
        const previousTrack = store.get(currentTrackAtom);
        if (previousTrack && !opts?.skipHistoryPush) {
          const h = [...store.get(historyAtom), previousTrack];
          store.set(
            historyAtom,
            h.length > MAX_HISTORY_TRACKS
              ? h.slice(h.length - MAX_HISTORY_TRACKS)
              : h,
          );
        }
        (v as any)._playingFrom = store.get(playbackSourceAtom);
        (v as any)._contextFrom = store.get(contextSourceAtom);
        // A song that was still starting won't do this any more.
        markPlaybackLoading(false);
        store.set(currentTrackAtom, v);
        try {
          await startVideoSession(store, {
            id: v.id,
            title: v.title,
            imageId: v.imageId,
            artist: v.artist?.name ?? v.artists?.[0]?.name,
            duration: v.duration,
          });
          return { ok: true };
        } catch (e) {
          console.error("Failed to play video:", e);
          return { ok: false, reason: "transient" };
        }
      }
      // Mutual exclusion: starting AUDIO stops any background video
      // (mirrors useVideoPlayback.closeVideo's atom clears).
      if (store.get(currentVideoAtom)) {
        store.set(videoPlayingAtom, false);
        store.set(videoStreamAtom, null);
        store.set(currentVideoAtom, null);
        store.set(videoExpandedAtom, false);
      }
      store.set(userPausedAtom, false);
      // The playing track may end while this one's stream is looked up; joining
      // the armed one then would leave its title over this track. Before the
      // title is set, so a join that just happened is overwritten by the click.
      const exclusiveOutput =
        store.get(exclusiveModeAtom) || store.get(bitPerfectAtom);
      // A file on a drive that has to wake up takes that long in any mode.
      const disarm = exclusiveOutput || isLocalTrack(track);
      const start = ++newestStart;
      if (disarm) {
        // The song before it can end, or be stopped, while this waits.
        const stops = stopCount();
        disarming++;
        await invoke("clear_next_track").catch(() => {});
        disarming--;
        if (start !== newestStart || stops !== stopCount())
          return { ok: false, reason: "superseded" };
      }
      const generation = ++playGenerationRef.current;
      const removals = localRemovals();
      const stamped = ensureQid(normalizeTrack(track));
      preloadImage(getTidalImageUrl(stamped.album?.cover, 640));
      preloadImage(getTidalImageUrl(stamped.album?.cover, 1280));

      // Save state for rollback
      const previousTrack = store.get(currentTrackAtom);
      const previousHistory = store.get(historyAtom);

      // Eagerly update UI so album art / blur transitions start immediately
      if (previousTrack && !opts?.skipHistoryPush) {
        const nextHistory = [...previousHistory, previousTrack];
        store.set(
          historyAtom,
          nextHistory.length > MAX_HISTORY_TRACKS
            ? nextHistory.slice(nextHistory.length - MAX_HISTORY_TRACKS)
            : nextHistory,
        );
      }
      // Store source context on track for history-based prev navigation
      (stamped as any)._playingFrom = store.get(playbackSourceAtom);
      (stamped as any)._contextFrom = store.get(contextSourceAtom);
      // Freeze position interpolation across the load gap so the bar doesn't
      // climb from 0 before the first sample is actually heard.
      markPlaybackLoading(true);
      store.set(currentTrackAtom, stamped);

      try {
        const info = await invokePlayWithRetry(store, stamped, () => {
          store.set(isPlayingAtom, false);
          showToast(i18n.t("menus:playback.preparingExclusive"), "info");
        });

        if (info === null) return { ok: false, reason: "superseded" };
        if (
          !isStartWanted(store, start, stamped, true) ||
          generation !== playGenerationRef.current
        ) {
          return { ok: false, reason: "superseded" };
        }
        if (disarm) window.dispatchEvent(new Event(GAPLESS_REARM_EVENT));
        store.set(streamInfoAtom, info);
        store.set(isPlayingAtom, true);
        store.set(consecutiveFailCountAtom, 0);
        // Playback confirmed — release the load gate and anchor from 0.
        markPlaybackLoading(false);

        // Notify backend for scrobbling
        invoke("notify_track_started", {
          payload: buildTrackStartedPayload(
            stamped,
            opts?.chosenByUser ?? true,
            store.get(playbackSourceAtom),
          ),
        }).catch(() => {});
        return { ok: true };
      } catch (error: any) {
        if (
          !isStartWanted(store, start, stamped, false) ||
          generation !== playGenerationRef.current
        ) {
          return { ok: false, reason: "superseded" };
        }
        // Rollback eager UI updates
        store.set(currentTrackAtom, previousTrack);
        store.set(historyAtom, previousHistory);
        // The old track may play on, and the backend dropped its next one.
        if (disarm) window.dispatchEvent(new Event(GAPLESS_REARM_EVENT));
        const removed =
          localRemovals() !== removals && removeLocalFromPlayback(store);
        console.error("Failed to play track:", error);
        store.set(isPlayingAtom, false);
        markPlaybackLoading(false);
        const silenced = silenceOlderSong(store);
        const blockedReason = getProxyBlockedReason(error);
        if (blockedReason) {
          // Checked BEFORE every other classifier so a blocked proxy can never
          // be mistaken for an unplayable track. If it were, playNext()'s skip
          // drain would walk the whole queue one refusal at a time, toasting
          // "Track unavailable — skipping" for tracks that are perfectly fine,
          // and stop only after emptying it. Toasted here and reported as its
          // own reason so every caller halts instead of advancing.
          showToast(blockedReason, "error");
          return { ok: false, reason: "blocked" };
        }
        if (isNetworkError(error)) {
          checkNetworkError(error);
          return { ok: false, reason: "network" };
        }
        if (isRateLimitedError(error)) {
          // Without this, a 429 from ANY endpoint (search, home, library) stops
          // the music permanently: nothing retries once the cooldown lapses.
          // Callers either pass retryOnRateLimit or leave the track where
          // playNext() reads first, so the resume doesn't skip it.
          if (opts?.retryOnRateLimit) {
            // The 429 hit before the pipeline was touched, so the old track is
            // still playing; stopping it emits no track-finished.
            void stopTrack();
            clearResumePoint();
            scheduleRateLimitResume(error, track, {
              contextFirst: opts.contextFirst,
            });
          } else {
            scheduleRateLimitResume(error);
          }
          return { ok: false, reason: "rate-limited" };
        }
        if (isUnplayableError(error)) {
          if (!opts?.suppressUnplayableToast) {
            showToast(i18n.t("common:trackUnavailable"), "info");
          }
          // The caller may play the next one, which a late stop would cancel.
          await Promise.all([removed, silenced]);
          return { ok: false, reason: "unplayable" };
        }
        window.dispatchEvent(
          new CustomEvent("playback-error", {
            detail: extractPlaybackError(error),
          }),
        );
        return { ok: false, reason: "transient" };
      }
    },
    [store, showToast, scheduleRateLimitResume],
  );

  playTrackRef.current = playTrack;

  const pauseTrack = useCallback(async () => {
    // Video is current → pause the shared <video>, never the audio pipeline.
    if (store.get(currentVideoAtom)) {
      videoElementRef.current?.pause();
      return;
    }
    store.set(userPausedAtom, true);
    try {
      await invoke("pause_track");
      store.set(isPlayingAtom, false);
    } catch (error) {
      console.error("Failed to pause track:", error);
    }
  }, [store]);

  const resumeTrack = useCallback(async () => {
    store.set(userPausedAtom, false);
    // Video is current → play the shared <video>.
    if (store.get(currentVideoAtom)) {
      videoElementRef.current?.play().catch(() => {});
      return;
    }
    // Restored video (post-relaunch / after closeVideo): the current track is a
    // video but there is no live session — start one instead of hitting the audio
    // backend with a video id (which 404s).
    const restored = store.get(currentTrackAtom);
    if (restored?.itemType === "video") {
      try {
        await startVideoSession(store, {
          id: restored.id,
          title: restored.title,
          imageId: restored.imageId,
          artist: restored.artist?.name ?? restored.artists?.[0]?.name,
          duration: restored.duration,
        });
      } catch (e) {
        console.error("Failed to resume video:", e);
      }
      return;
    }
    const track = restored;
    if (!track) return;
    const start = newestStart;
    try {
      const isFinished = await invoke<boolean>("is_track_finished");
      if (isFinished) {
        // Where an error stopped the track, if it did; otherwise a replay of a
        // finished track from the top.
        const startSecs = peekResumePoint(track.id, track.duration);
        const errors = audioErrorCount();
        // Gate interpolation so the bar doesn't show the stale position
        // during the reload.
        markPlaybackLoading(true);
        const info = await invokePlayWithRetry(
          store,
          track,
          () => {
            store.set(isPlayingAtom, false);
            showToast(i18n.t("menus:playback.preparingExclusive"), "info");
          },
          startSecs,
        );
        if (info === null) return;
        if (!isStartWanted(store, start, track, true)) return;
        // It failed already: the error has said so and stopped it.
        if (audioErrorCount() !== errors) {
          markPlaybackLoading(false);
          return;
        }
        store.set(streamInfoAtom, info);
        // Seeked while the stream was being fetched: go there instead.
        let at = startSecs ?? 0;
        const moved = currentResumePoint();
        clearResumePoint();
        if (moved?.trackId === track.id) {
          at = moved.secs;
          await invoke("seek_track", { positionSecs: at }).catch(() => {});
        }
        // Clears the load gate and re-emits to the miniplayer.
        notifySeek(at);
        window.dispatchEvent(new Event(GAPLESS_REARM_EVENT));

        if (startSecs !== undefined) {
          // The same listen, carried on from where it stopped.
          invoke("notify_track_resumed").catch(() => {});
        } else {
          // Notify backend so the replay is scrobbled
          invoke("notify_track_started", {
            payload: buildTrackStartedPayload(
              track,
              true,
              store.get(playbackSourceAtom),
            ),
          }).catch(() => {});
        }
      } else {
        await invoke("resume_track");
      }
      store.set(isPlayingAtom, true);
    } catch (error) {
      if (!isStartWanted(store, start, track, false)) return;
      console.error("Failed to resume track:", error);
      store.set(isPlayingAtom, false);
      markPlaybackLoading(false);
      if (isNetworkError(error)) {
        checkNetworkError(error);
      } else if (isRateLimitedError(error)) {
        showToast(
          i18n.t("menus:playback.tryAgainIn", {
            seconds: retryAfterSecs(error) ?? 5,
          }),
          "info",
        );
      } else if (isUnplayableError(error)) {
        showToast(i18n.t("common:trackUnavailable"), "info");
      } else {
        window.dispatchEvent(
          new CustomEvent("playback-error", {
            detail: extractPlaybackError(error),
          }),
        );
      }
    }
  }, [store, showToast]);

  const togglePlayPause = useCallback(async () => {
    // For a LIVE video, decide from the element itself — videoPlayingAtom trails the
    // <video> play/pause DOM events, so a rapid double-press off the atom could land
    // on the wrong state. Fall back to the atom only when the element isn't mounted
    // yet, then to the audio isPlaying state.
    const el = store.get(currentVideoAtom) ? videoElementRef.current : null;
    const playing = el
      ? !el.paused
      : store.get(currentVideoAtom)
        ? store.get(videoPlayingAtom)
        : store.get(isPlayingAtom);
    if (playing) await pauseTrack();
    else await resumeTrack();
  }, [store, pauseTrack, resumeTrack]);

  /** Peek the next track for gapless registration. Returns null unless the next track
   *  is the AVAILABLE head of manual/context queue. Read-only: never mutates any atom. */
  const predictNextTrack = useCallback((): Track | null => {
    // Armed now, it would join the song still playing: a file can take long
    // to start. It is armed once the start has its reply.
    if (isPlayStarting() && isLocalTrack(store.get(currentTrackAtom)))
      return null;
    const prefs = readContentPrefs(store);
    return pickGaplessNext({
      repeat: store.get(repeatAtom),
      manualHead: store.get(manualQueueAtom)[0] ?? null,
      contextHead: store.get(queueAtom)[0] ?? null,
      currentTrack: store.get(currentTrackAtom),
      isBlocked: (t) => isContentBlocked(t, prefs),
    });
  }, [store]);

  /** Bookkeeping for a track the backend is ALREADY playing gaplessly.
   *  Mirrors playTrack's success path WITHOUT invoking play: bumps the generation
   *  guard (aborts any in-flight playTrack writes), pushes history, stamps source
   *  context, sets current/streamInfo, preserves user-pause intent, and fires the
   *  scrobble notify. */
  const advanceToTrack = useCallback(
    (track: Track, info: StreamInfo) => {
      ++playGenerationRef.current; // abort any in-flight playTrack writes
      clearResumePoint();
      const stamped = ensureQid(normalizeTrack(track));
      preloadImage(getTidalImageUrl(stamped.album?.cover, 640));
      preloadImage(getTidalImageUrl(stamped.album?.cover, 1280));
      const prev = store.get(currentTrackAtom);
      if (prev) {
        const h = [...store.get(historyAtom), prev];
        store.set(
          historyAtom,
          h.length > MAX_HISTORY_TRACKS
            ? h.slice(h.length - MAX_HISTORY_TRACKS)
            : h,
        );
      }
      (stamped as any)._playingFrom = store.get(playbackSourceAtom);
      (stamped as any)._contextFrom = store.get(contextSourceAtom);
      store.set(currentTrackAtom, stamped); // cascades MPRIS/Discord/position reset
      store.set(streamInfoAtom, info);
      // At a gapless advance the pipeline is definitionally rolling, so the new track IS
      // playing unless the USER paused. Use explicit pause intent via the GLOBAL
      // userPausedAtom (written by every pauseTrack/resumeTrack path, instance-independent),
      // NOT the per-hook ref and NOT the (possibly transient) isPlayingAtom.
      store.set(isPlayingAtom, !store.get(userPausedAtom));
      store.set(consecutiveFailCountAtom, 0);
      // The generation bump above aborts any in-flight playTrack, which would
      // otherwise return early without clearing its load gate. Release it here so
      // the gate can't stay stuck and freeze the position bar on this new track.
      markPlaybackLoading(false);
      invoke("notify_track_started", {
        payload: buildTrackStartedPayload(
          stamped,
          false,
          store.get(playbackSourceAtom),
        ),
      }).catch(() => {});
    },
    [store],
  );

  const setVolume = useCallback(
    async (level: number) => {
      if (isVolumeLocked(store)) {
        store.set(tvVolumeLockedPingAtom, (n) => n + 1);
        return;
      }
      store.set(volumeAtom, level); // the <video> element reads this atom
      // Never push a non-unity level to the GStreamer pipeline while bit-perfect
      // is on — that would attenuate (and un-bit-perfect) audio playback.
      if (store.get(bitPerfectAtom)) return;
      try {
        await invoke("set_volume", { level });
      } catch (error) {
        console.error("Failed to set volume:", error);
      }
    },
    [store],
  );

  const setVolumeNormalization = useCallback(
    async (enabled: boolean) => {
      store.set(volumeNormalizationAtom, enabled);
      try {
        await invoke("set_volume_normalization", { enabled });
      } catch (error) {
        console.error("Failed to set volume normalization:", error);
      }
    },
    [store],
  );

  const rampVolume = useCallback(
    async (from: number, to: number, durationMs = 300, steps = 12) => {
      if (Math.abs(from - to) < 1e-4) return;
      for (let i = 1; i <= steps; i++) {
        const t = i / steps;
        const level = from + (to - from) * t;
        store.set(volumeAtom, level);
        try {
          await invoke("set_volume", { level });
        } catch (error) {
          console.error("Failed to set volume:", error);
        }
        if (i < steps)
          await new Promise((r) => setTimeout(r, durationMs / steps));
      }
    },
    [store],
  );

  const setBitPerfect = useCallback(
    async (enabled: boolean) => {
      const currentlyEnabled = store.get(bitPerfectAtom);
      if (enabled === currentlyEnabled) return;

      if (enabled) {
        // Save current state so we can restore on disable.
        const prevVolume = store.get(volumeAtom);
        store.set(bitPerfectPreviousStateAtom, {
          volume: prevVolume,
          volumeNormalization: store.get(volumeNormalizationAtom),
        });
        // Ramp BEFORE flipping bit-perfect — the setVolume short-circuit
        // would block updates otherwise.
        await rampVolume(prevVolume, 1.0);
        store.set(volumeNormalizationAtom, false);
        try {
          await invoke("set_volume_normalization", { enabled: false });
        } catch (error) {
          console.error("Failed to set volume normalization:", error);
        }
        store.set(bitPerfectAtom, true);
        try {
          await invoke("set_bit_perfect", { enabled: true });
        } catch (error) {
          console.error("Failed to set bit perfect:", error);
        }
      } else {
        // Flip the atom FIRST so the ramp's setVolume calls go through.
        store.set(bitPerfectAtom, false);
        try {
          await invoke("set_bit_perfect", { enabled: false });
        } catch (error) {
          console.error("Failed to set bit perfect:", error);
        }
        const prev = store.get(bitPerfectPreviousStateAtom);
        if (prev) {
          await rampVolume(store.get(volumeAtom), prev.volume);
          store.set(volumeNormalizationAtom, prev.volumeNormalization);
          try {
            await invoke("set_volume_normalization", {
              enabled: prev.volumeNormalization,
            });
          } catch (error) {
            console.error("Failed to set volume normalization:", error);
          }
          store.set(bitPerfectPreviousStateAtom, null);
        }
      }
    },
    [store, rampVolume],
  );

  const seekTo = useCallback(
    async (positionSecs: number) => {
      try {
        await invoke("seek_track", { positionSecs });
        notifySeek(positionSecs);
      } catch (error) {
        // Stopped by an error: Play resumes where the bar was moved to.
        const track = store.get(currentTrackAtom);
        if (track && currentResumePoint()?.trackId === track.id) {
          moveResumePoint(track.id, positionSecs);
          notifySeek(positionSecs);
          return;
        }
        console.error("Failed to seek:", error);
      }
    },
    [store],
  );

  /** One write to the queue, however many songs. */
  const queueMany = useCallback(
    (
      entries: { track: Track; source?: ManualTrackSource }[],
      where: "next" | "end",
    ) => {
      const prefs = readContentPrefs(store);
      const added: QueuedTrack[] = [];
      for (const { track, source } of entries) {
        if (isContentBlocked(track, prefs)) continue;
        const stamped = stampQid(normalizeTrack(track));
        if (source) stamped._source = source;
        added.push(stamped);
      }
      if (added.length === 0) return;
      const queue = store.get(manualQueueAtom);
      store.set(
        manualQueueAtom,
        where === "next" ? [...added, ...queue] : [...queue, ...added],
      );
    },
    [store],
  );

  const addToQueue = useCallback(
    (track: Track, source?: ManualTrackSource) =>
      queueMany([{ track, source }], "end"),
    [queueMany],
  );

  const playNextInQueue = useCallback(
    (track: Track, source?: ManualTrackSource) =>
      queueMany([{ track, source }], "next"),
    [queueMany],
  );

  const bumpQueueEpoch = useCallback(() => {
    store.set(queueEpochAtom, store.get(queueEpochAtom) + 1);
  }, [store]);

  const setQueueTracks = useCallback(
    (
      tracks: Track[],
      options?: {
        albumMode?: boolean;
        reorder?: boolean;
        manualCount?: number;
        clearManual?: boolean;
        source?: {
          type: string;
          id: string | number;
          name: string;
          image?: string;
          subtitle?: string;
          mixType?: string;
          radioOf?: RadioOf;
          allTracks: Track[];
        };
      },
    ) => {
      if (options?.reorder) {
        // Drag-and-drop reorder: preserve existing _qids, split back into manual/context
        const mc = options.manualCount ?? 0;
        const stamped = tracks.map((t) => ensureQid(normalizeTrack(t)));
        store.set(manualQueueAtom, stamped.slice(0, mc));
        store.set(queueAtom, stamped.slice(mc));
        return;
      }
      bumpQueueEpoch();
      const prefs = readContentPrefs(store);
      const eligible = tracks.filter((t) => !isContentBlocked(t, prefs));
      store.set(useTrackGainAtom, !options?.albumMode);
      store.set(originalQueueAtom, null);
      if (options?.clearManual) store.set(manualQueueAtom, []);
      store.set(contextSourceAtom, null);
      store.set(
        playbackSourceAtom,
        options?.source
          ? {
              type: options.source.type,
              id: options.source.id,
              name: options.source.name,
              image: options.source.image,
              subtitle: options.source.subtitle,
              mixType: options.source.mixType,
              radioOf: options.source.radioOf,
              tracks: stampQids(options.source.allTracks.map(normalizeTrack)),
            }
          : null,
      );
      store.set(queueAtom, stampQids(eligible.map(normalizeTrack)));
    },
    [store, bumpQueueEpoch],
  );

  const playSingle = useCallback(
    async (track: Track): Promise<PlayResult> => {
      const blocked = contentBlockReason(track, readContentPrefs(store));
      if (blocked) {
        showToast(blockedMessage(blocked), "info");
        return { ok: false, reason: "filtered" };
      }
      setQueueTracks([]);
      return playTrack(track, { retryOnRateLimit: true });
    },
    [store, showToast, setQueueTracks, playTrack],
  );

  const appendToQueue = useCallback(
    (
      newTracks: Track[],
      options?: {
        shuffle?: boolean;
        source?: { type: string; id: string | number };
      },
    ) => {
      const prefs = readContentPrefs(store);
      const eligible = newTracks.filter((t) => !isContentBlocked(t, prefs));
      if (eligible.length === 0) return;
      const stamped = stampQids(eligible.map(normalizeTrack));

      const owner = options?.source;
      const matches = (s: PlaybackSource | null) =>
        !!s && (!owner || (s.type === owner.type && s.id === owner.id));
      const ctx = owner ? store.get(contextSourceAtom) : null;
      const playing = store.get(playbackSourceAtom);
      if (matches(ctx)) {
        store.set(contextSourceAtom, {
          ...ctx!,
          tracks: [...ctx!.tracks, ...stamped],
        });
      } else if (matches(playing)) {
        store.set(playbackSourceAtom, {
          ...playing!,
          tracks: [...playing!.tracks, ...stamped],
        });
      }

      const shuffleMode = store.get(shuffleAtom);
      if (shuffleMode || options?.shuffle) {
        if (shuffleMode) {
          const orig = store.get(originalQueueAtom);
          if (orig) {
            store.set(originalQueueAtom, [...orig, ...stamped]);
          }
        }
        const queue = [...store.get(queueAtom)];
        for (const track of stamped) {
          // Never in front of the head, so "up next" stays put.
          const idx =
            queue.length === 0
              ? 0
              : 1 + Math.floor(Math.random() * queue.length);
          queue.splice(idx, 0, track);
        }
        store.set(queueAtom, queue);
      } else {
        store.set(queueAtom, [...store.get(queueAtom), ...stamped]);
      }
    },
    [store],
  );

  const removeFromQueue = useCallback(
    (index: number) => {
      const manual = store.get(manualQueueAtom);
      if (index < manual.length) {
        // Remove from manual queue
        store.set(
          manualQueueAtom,
          manual.filter((_, i) => i !== index),
        );
      } else {
        // Remove from context queue (adjust index)
        const ctxIndex = index - manual.length;
        const queue = store.get(queueAtom);
        const removed = queue[ctxIndex];
        store.set(
          queueAtom,
          queue.filter((_, i) => i !== ctxIndex),
        );
        // Sync originalQueueAtom for context tracks
        if (removed) {
          const orig = store.get(originalQueueAtom);
          if (orig) {
            store.set(
              originalQueueAtom,
              orig.filter((t) => t._qid !== removed._qid),
            );
          }
        }
      }
    },
    [store],
  );

  const playNext = useCallback(
    async (options?: { explicit?: boolean; contextFirst?: boolean }) => {
      if (playNextLockRef.current) return;
      playNextLockRef.current = true;
      const removals = localRemovals();
      store.set(userPausedAtom, false);
      try {
        const repeatMode = store.get(repeatAtom);

        // Repeat-one: replay current track unless explicit skip
        if (repeatMode === 2 && !options?.explicit) {
          const current = store.get(currentTrackAtom);
          if (current) {
            if (current.itemType === "video") {
              // In-place loop: the element already holds the stream, so just
              // rewind — the autoplay guard would otherwise block a re-attach.
              const v = videoElementRef.current;
              if (v) {
                v.currentTime = 0;
                v.play().catch(() => {});
              } else {
                try {
                  await startVideoSession(store, {
                    id: current.id,
                    title: current.title,
                    imageId: current.imageId,
                    artist: current.artist?.name ?? current.artists?.[0]?.name,
                    duration: current.duration,
                  });
                } catch (e) {
                  console.error("Failed to repeat video:", e);
                }
              }
              return;
            }
            // In-place replay: currentTrackAtom is unchanged, so no track-change
            // reset fires. Gate interpolation so the bar doesn't keep climbing
            // past the old track's end during the reload.
            markPlaybackLoading(true);
            const start = newestStart;
            try {
              const info = await invokePlayWithRetry(store, current, () => {
                store.set(isPlayingAtom, false);
                showToast(i18n.t("menus:playback.preparingExclusive"), "info");
              });
              if (info === null) return;
              if (!isStartWanted(store, start, current, true)) return;
              store.set(streamInfoAtom, info);
              store.set(isPlayingAtom, true);
              // Restart from 0; clears the load gate and re-emits to the miniplayer.
              notifySeek(0);
              window.dispatchEvent(new Event(GAPLESS_REARM_EVENT));
              invoke("notify_track_started", {
                payload: buildTrackStartedPayload(
                  current,
                  false,
                  store.get(playbackSourceAtom),
                ),
              }).catch(() => {});
            } catch (error: any) {
              if (!isStartWanted(store, start, current, false)) return;
              markPlaybackLoading(false);
              console.error("Failed to repeat track:", error);
              store.set(isPlayingAtom, false);
              if (isNetworkError(error)) {
                checkNetworkError(error);
              } else if (isRateLimitedError(error)) {
                // Repeat-one replays currentTrackAtom in place, so the resume's
                // playNext() lands back on this same branch and retries it.
                scheduleRateLimitResume(error);
              } else if (isUnplayableError(error)) {
                showToast(i18n.t("common:trackUnavailable"), "info");
              } else {
                // Without this the chain simply ended: a refusal the other
                // classifiers do not recognise — a blocked proxy above all —
                // stopped the song and said nothing at all.
                window.dispatchEvent(
                  new CustomEvent("playback-error", {
                    detail: extractPlaybackError(error),
                  }),
                );
              }
            }
            return;
          }
        }

        // Stop old pipeline to prevent stale track-finished events. It also
        // ends the listen, so there is nothing left to resume.
        await stopTrack();
        clearResumePoint();

        // Skip-loop helpers (issue #71). Counter resets on explicit user skip
        // so mashing Next across removed tracks never trips the cap. Only real
        // load failures count: a track greyed out by its metadata is dropped
        // without a try, so a run of them must not stop playback.
        if (options?.explicit) {
          store.set(consecutiveFailCountAtom, 0);
        }
        let toastedSkipThisCall = false;
        const toastSkipOnce = () => {
          if (toastedSkipThisCall) return;
          showToast(i18n.t("menus:playback.skippingUnavailable"), "info");
          toastedSkipThisCall = true;
        };
        const recordUnplayableAndCheckCap = (): boolean => {
          const next = store.get(consecutiveFailCountAtom) + 1;
          store.set(consecutiveFailCountAtom, next);
          if (next >= MAX_CONSECUTIVE_PLAY_FAILS) {
            showToast(i18n.t("menus:playback.stoppedAfterFailures"), "error");
            store.set(consecutiveFailCountAtom, 0);
            store.set(isPlayingAtom, false);
            return true;
          }
          toastSkipOnce();
          return false;
        };

        // A dead clicked track advances within its own collection; the manual
        // queue drains first only when that collection has nothing playable.
        const contextPrefs = readContentPrefs(store);
        const skipManual =
          !!options?.contextFirst &&
          store
            .get(queueAtom)
            .some(
              (t) =>
                !isTrackUnavailable(t) && !isContentBlocked(t, contextPrefs),
            );

        // Drain manual queue first (skip past unavailable tracks)
        while (!skipManual && store.get(manualQueueAtom).length > 0) {
          const manualNow = store.get(manualQueueAtom);
          const [nextTrack, ...rest] = manualNow;

          if (isContentBlocked(nextTrack, readContentPrefs(store))) {
            store.set(manualQueueAtom, rest);
            continue;
          }

          // Pre-check: skip via metadata flags, no backend round-trip.
          if (isTrackUnavailable(nextTrack)) {
            store.set(manualQueueAtom, rest);
            toastSkipOnce();
            continue;
          }

          store.set(manualQueueAtom, rest);

          // Update playbackSourceAtom if this manual track has a source tag
          const manualSource = (nextTrack as QueuedTrack)._source;
          const prevPlaybackSource = store.get(playbackSourceAtom);
          const prevContextSource = store.get(contextSourceAtom);
          if (manualSource) {
            if (!prevContextSource) {
              store.set(contextSourceAtom, prevPlaybackSource);
            }
            store.set(playbackSourceAtom, {
              type: manualSource.type,
              id: manualSource.id,
              name: manualSource.name,
              image: manualSource.image,
              subtitle: manualSource.subtitle,
              mixType: manualSource.mixType,
              radioOf: manualSource.radioOf,
              tracks: [],
            });
          }

          // Reset re-entry guard so the loop can call playTrack tightly.
          lastPlayInvokeRef.current = 0;
          const result = await playTrack(nextTrack, {
            chosenByUser: !!options?.explicit,
            suppressUnplayableToast: true,
          });
          if (result.ok || result.reason === "superseded") return;

          if (result.reason === "unplayable") {
            // Track never played — roll back the speculative source mutation.
            if (manualSource) {
              store.set(playbackSourceAtom, prevPlaybackSource);
              store.set(contextSourceAtom, prevContextSource);
            }
            if (recordUnplayableAndCheckCap()) return;
            continue;
          }
          // Network, blocked or transient: preserve current behaviour — re-insert
          // and bail. Only "unplayable" advances; a blocked proxy and a dead
          // network are conditions of the connection, not of this track, so
          // skipping past them would drain the queue without playing anything.
          if (manualSource) {
            store.set(playbackSourceAtom, prevPlaybackSource);
            store.set(contextSourceAtom, prevContextSource);
          }
          store.set(manualQueueAtom, [
            nextTrack,
            ...store.get(manualQueueAtom),
          ]);
          return;
        }

        // Restore context source when manual queue is exhausted
        const stashedSource = store.get(contextSourceAtom);
        if (stashedSource) {
          store.set(playbackSourceAtom, stashedSource);
          store.set(contextSourceAtom, null);
        }

        // Drain context queue (skip past unavailable tracks)
        while (store.get(queueAtom).length > 0) {
          const queueNow = store.get(queueAtom);
          const [nextTrack, ...rest] = queueNow;
          const isAutoplay = autoplayIdsRef.current.has(nextTrack.id);

          if (isContentBlocked(nextTrack, readContentPrefs(store))) {
            autoplayIdsRef.current.delete(nextTrack.id);
            store.set(queueAtom, rest);
            const origPre = store.get(originalQueueAtom);
            if (origPre) {
              store.set(
                originalQueueAtom,
                origPre.filter((t) => t._qid !== nextTrack._qid),
              );
            }
            continue;
          }

          // Pre-check: also filter originalQueueAtom so the skipped track
          // doesn't reappear when shuffle is toggled off.
          if (isTrackUnavailable(nextTrack)) {
            autoplayIdsRef.current.delete(nextTrack.id);
            store.set(queueAtom, rest);
            const origPre = store.get(originalQueueAtom);
            if (origPre) {
              store.set(
                originalQueueAtom,
                origPre.filter((t) => t._qid !== nextTrack._qid),
              );
            }
            toastSkipOnce();
            continue;
          }

          autoplayIdsRef.current.delete(nextTrack.id);
          store.set(queueAtom, rest);
          const orig = store.get(originalQueueAtom);
          if (orig) {
            store.set(
              originalQueueAtom,
              orig.filter((t) => t._qid !== nextTrack._qid),
            );
          }

          lastPlayInvokeRef.current = 0;
          const result = await playTrack(nextTrack, {
            chosenByUser: !isAutoplay,
            suppressUnplayableToast: true,
          });
          if (result.ok || result.reason === "superseded") return;

          if (result.reason === "unplayable") {
            // Already filtered from both queues above. Keep advancing.
            if (recordUnplayableAndCheckCap()) return;
            continue;
          }
          // Network, blocked or transient: re-insert and bail. See above — the
          // track stays at the head of the queue so it plays once the condition
          // clears, and the skip counter is deliberately untouched.
          store.set(queueAtom, [nextTrack, ...store.get(queueAtom)]);
          if (orig) {
            store.set(originalQueueAtom, orig);
          }
          return;
        }

        if (skipManual && store.get(manualQueueAtom).length > 0) {
          playNextLockRef.current = false;
          await playNext({ explicit: true });
          return;
        }

        if (repeatMode === 1) {
          // Repeat-all: rebuild from source (Bug 2) or history+current fallback
          const repeatSource =
            store.get(contextSourceAtom) ?? store.get(playbackSourceAtom);
          const sourceTracks = repeatSource?.tracks;
          const hasSource = !!(sourceTracks && sourceTracks.length > 0);
          const raw = hasSource
            ? sourceTracks
            : [
                ...store.get(historyAtom),
                ...(store.get(currentTrackAtom)
                  ? [store.get(currentTrackAtom)!]
                  : []),
              ];
          // Pre-filter unavailable so the rebuilt queue doesn't immediately hit them.
          const prefs = readContentPrefs(store);
          const all = stampQids(
            raw.filter(
              (t) => !isContentBlocked(t, prefs) && !isTrackUnavailable(t),
            ),
          );

          if (all.length > 0) {
            const ordered = store.get(shuffleAtom)
              ? fisherYatesShuffle(all)
              : all;
            const [first, ...rest] = ordered;
            store.set(queueAtom, rest);
            // Bug 6 fix: preserve originalQueueAtom when shuffle is on (exclude currently playing track)
            store.set(
              originalQueueAtom,
              store.get(shuffleAtom)
                ? all.filter((t) => t._qid !== first._qid)
                : null,
            );
            // Source-backed loops keep history so Previous + the history view
            // survive the loop; the history-derived fallback clears it so the
            // rebuilt queue doesn't grow each loop.
            if (!hasSource) store.set(historyAtom, []);
            const result = await playTrack(
              first,
              hasSource ? undefined : { skipHistoryPush: true },
            );
            if (!result.ok && result.reason === "unplayable") {
              // First track lied about its metadata. Release the lock and re-enter
              // playNext so the context-queue skip-loop handles the rest.
              toastedSkipThisCall = true; // by playTrack
              if (recordUnplayableAndCheckCap()) return;
              playNextLockRef.current = false;
              await playNext();
              return;
            } else if (!result.ok && result.reason === "rate-limited") {
              // The queue holds only `rest`; the resume is a playNext(), so
              // without this the rebuilt loop would lose its first track.
              requeueHead(first);
            }
          } else {
            store.set(isPlayingAtom, false);
          }
        } else if (store.get(autoplayAtom)) {
          const current = store.get(currentTrackAtom);
          const trackMixId = current?.mixes?.TRACK_MIX;
          if (current && trackMixId) {
            try {
              const historyIds = new Set(
                store.get(historyAtom).map((t) => t.id),
              );
              historyIds.add(current.id);
              const { tracks: radio } = await getMixItems(trackMixId);
              const prefs = readContentPrefs(store);
              const fresh = radio.filter(
                (t) =>
                  !historyIds.has(t.id) &&
                  !isContentBlocked(t, prefs) &&
                  !isTrackUnavailable(t),
              );
              if (fresh.length > 0) {
                const [next, ...rest] = fresh;
                autoplayIdsRef.current = new Set(rest.map((t) => t.id));
                bumpQueueEpoch();
                store.set(queueAtom, stampQids(rest.map(normalizeTrack)));
                store.set(useTrackGainAtom, true); // radio = mixed context
                const result = await playTrack(next, { chosenByUser: false });
                if (!result.ok && result.reason === "unplayable") {
                  playNextLockRef.current = false;
                  await playNext();
                  return;
                } else if (!result.ok && result.reason === "rate-limited") {
                  // Same as above: `next` is in neither queue, so the resume
                  // would start the radio one track in.
                  requeueHead(next);
                }
                return;
              }
            } catch (error: unknown) {
              if (isNetworkError(error)) {
                checkNetworkError(error);
              } else if (isRateLimitedError(error)) {
                // Highest-volume burst in the app: a 429 here used to stop
                // playback with no toast and nothing to restart it.
                scheduleRateLimitResume(error);
              }
              /* fall through to stop */
            }
          }
          store.set(isPlayingAtom, false);
        } else {
          store.set(isPlayingAtom, false);
        }
      } finally {
        playNextLockRef.current = false;
        // What it put back can be from before they were deleted.
        if (localRemovals() !== removals) void removeLocalFromPlayback(store);
      }
    },
    [store, playTrack, scheduleRateLimitResume, requeueHead, bumpQueueEpoch],
  );

  playNextRef.current = playNext;

  const playPrevious = useCallback(async () => {
    if (playNextLockRef.current) return;
    playNextLockRef.current = true;
    const removals = localRemovals();
    try {
      const pos = getInterpolatedPosition();
      if (pos > 3) {
        try {
          await invoke("seek_track", { positionSecs: 0 });
        } catch {
          // No pipeline (stopped, or torn down after an error): there is
          // nothing to rewind, and Play restarts the track from the top.
        }
        clearResumePoint();
        notifySeek(0);
        return;
      }

      cancelPendingResume();
      // Explicit user action — clear the skip-loop counter.
      store.set(consecutiveFailCountAtom, 0);
      store.set(userPausedAtom, false);

      // Stop old pipeline to prevent stale track-finished events. It also
      // ends the listen, so there is nothing left to resume.
      await stopTrack();
      clearResumePoint();

      // Mutual exclusion: clear any background video. If the resolved previous
      // item is itself a video, startVideoSession (below) re-establishes these.
      if (store.get(currentVideoAtom)) {
        store.set(videoPlayingAtom, false);
        store.set(videoStreamAtom, null);
        store.set(currentVideoAtom, null);
        store.set(videoExpandedAtom, false);
      }

      const history = store.get(historyAtom);
      if (history.length > 0) {
        const newHistory = [...history];
        const prevTrack = newHistory.pop()!;

        // Save full state snapshot for rollback
        const savedCurrentTrack = store.get(currentTrackAtom);
        const savedQueue = store.get(queueAtom);
        const savedOriginalQueue = store.get(originalQueueAtom);
        const savedManualQueue = store.get(manualQueueAtom);
        const savedPlaybackSource = store.get(playbackSourceAtom);
        const savedContextSource = store.get(contextSourceAtom);

        // Eagerly update all state (including UI)
        store.set(historyAtom, newHistory);
        if (savedCurrentTrack) {
          // Always push to manual queue with source tag so forward navigation
          // restores the correct "Playing from" via playNext's _source handling
          const src = savedPlaybackSource;
          const sourceTag = src
            ? {
                type: src.type,
                id: src.id,
                name: src.name,
                image: src.image,
                subtitle: src.subtitle,
                mixType: src.mixType,
                radioOf: src.radioOf,
              }
            : undefined;
          const tagged = sourceTag
            ? { ...savedCurrentTrack, _source: sourceTag }
            : savedCurrentTrack;
          store.set(manualQueueAtom, [tagged, ...savedManualQueue]);
        }

        // Restore source from history entry for correct "Playing from" display
        const prevPlayingFrom = (prevTrack as any)._playingFrom;
        if (prevPlayingFrom !== undefined) {
          store.set(playbackSourceAtom, prevPlayingFrom);
          store.set(contextSourceAtom, (prevTrack as any)._contextFrom ?? null);
        }

        // Stamp source context on prevTrack for future history entries
        (prevTrack as any)._playingFrom = store.get(playbackSourceAtom);
        (prevTrack as any)._contextFrom = store.get(contextSourceAtom);
        // Freeze interpolation across the load gap so the bar doesn't climb
        // from 0 before the previous track's first sample is heard.
        markPlaybackLoading(true);
        const start = ++newestStart;
        store.set(currentTrackAtom, prevTrack);

        if (prevTrack.itemType === "video") {
          markPlaybackLoading(false);
          try {
            await startVideoSession(store, {
              id: prevTrack.id,
              title: prevTrack.title,
              imageId: prevTrack.imageId,
              artist: prevTrack.artist?.name ?? prevTrack.artists?.[0]?.name,
              duration: prevTrack.duration,
            });
          } catch (e) {
            console.error("Failed to play previous video:", e);
          }
          return;
        }

        try {
          preloadImage(getTidalImageUrl(prevTrack.album?.cover, 640));
          preloadImage(getTidalImageUrl(prevTrack.album?.cover, 1280));
          const info = await invokePlayWithRetry(store, prevTrack, () => {
            store.set(isPlayingAtom, false);
            showToast(i18n.t("menus:playback.preparingExclusive"), "info");
          });
          if (info === null) return;
          if (!isStartWanted(store, start, prevTrack, true)) return;
          store.set(streamInfoAtom, info);
          store.set(isPlayingAtom, true);
          markPlaybackLoading(false);
          if (isLocalTrack(prevTrack))
            window.dispatchEvent(new Event(GAPLESS_REARM_EVENT));

          // Notify backend for scrobbling
          invoke("notify_track_started", {
            payload: buildTrackStartedPayload(
              prevTrack,
              true,
              store.get(playbackSourceAtom),
            ),
          }).catch(() => {});
        } catch (error: any) {
          if (!isStartWanted(store, start, prevTrack, false)) return;
          // Rollback all state
          store.set(currentTrackAtom, savedCurrentTrack);
          store.set(historyAtom, history);
          store.set(queueAtom, savedQueue);
          store.set(originalQueueAtom, savedOriginalQueue);
          store.set(manualQueueAtom, savedManualQueue);
          store.set(playbackSourceAtom, savedPlaybackSource);
          store.set(contextSourceAtom, savedContextSource);
          console.error("Failed to play previous track:", error);
          store.set(isPlayingAtom, false);
          markPlaybackLoading(false);
          if (isNetworkError(error)) {
            checkNetworkError(error);
          } else if (isRateLimitedError(error)) {
            showToast(
              i18n.t("menus:playback.tryAgainIn", {
                seconds: retryAfterSecs(error) ?? 5,
              }),
              "info",
            );
          } else if (isUnplayableError(error)) {
            showToast(i18n.t("common:trackUnavailable"), "info");
          } else {
            window.dispatchEvent(
              new CustomEvent("playback-error", {
                detail: extractPlaybackError(error),
              }),
            );
          }
        }
      } else {
        // Bug 1 fix: try source fallback when history is empty
        const source = store.get(playbackSourceAtom);
        const current = store.get(currentTrackAtom);
        if (source && current) {
          const idx = source.tracks.findIndex((t) => t.id === current.id);
          const prefs = readContentPrefs(store);
          let p = idx - 1;
          while (
            p >= 0 &&
            (isContentBlocked(source.tracks[p], prefs) ||
              isTrackUnavailable(source.tracks[p]))
          ) {
            p--;
          }
          if (idx > 0 && p >= 0) {
            const prevTrack = stampQid(source.tracks[p]);

            // Save state for rollback
            const savedQueue = store.get(queueAtom);
            const savedOriginalQueue = store.get(originalQueueAtom);
            const savedManualQueue = store.get(manualQueueAtom);

            // Push current back onto queue
            if (savedManualQueue.length > 0) {
              // Push to front of manual queue with source tag
              const src = store.get(playbackSourceAtom);
              const sourceTag = src
                ? {
                    type: src.type,
                    id: src.id,
                    name: src.name,
                    image: src.image,
                    subtitle: src.subtitle,
                    mixType: src.mixType,
                    radioOf: src.radioOf,
                  }
                : undefined;
              const tagged = sourceTag
                ? { ...current, _source: sourceTag }
                : current;
              store.set(manualQueueAtom, [tagged, ...savedManualQueue]);
            } else {
              store.set(queueAtom, [current, ...savedQueue]);
              // Bug G fix: insert at correct position in originalQueueAtom
              if (savedOriginalQueue) {
                const sourceIdx = source.tracks.findIndex(
                  (t) => t.id === current.id,
                );
                if (sourceIdx >= 0) {
                  const insertIdx = savedOriginalQueue.findIndex((t) => {
                    const tIdx = source.tracks.findIndex((s) => s.id === t.id);
                    return tIdx > sourceIdx;
                  });
                  const newOrig = [...savedOriginalQueue];
                  newOrig.splice(
                    insertIdx === -1 ? savedOriginalQueue.length : insertIdx,
                    0,
                    current,
                  );
                  store.set(originalQueueAtom, newOrig);
                } else {
                  store.set(originalQueueAtom, [
                    current,
                    ...savedOriginalQueue,
                  ]);
                }
              }
            }

            // Eagerly update UI
            markPlaybackLoading(true);
            const start = ++newestStart;
            store.set(currentTrackAtom, prevTrack);

            if (prevTrack.itemType === "video") {
              markPlaybackLoading(false);
              try {
                await startVideoSession(store, {
                  id: prevTrack.id,
                  title: prevTrack.title,
                  imageId: prevTrack.imageId,
                  artist:
                    prevTrack.artist?.name ?? prevTrack.artists?.[0]?.name,
                  duration: prevTrack.duration,
                });
              } catch (e) {
                console.error("Failed to play previous video:", e);
              }
              return;
            }

            try {
              const info = await invokePlayWithRetry(store, prevTrack, () => {
                store.set(isPlayingAtom, false);
                showToast(i18n.t("menus:playback.preparingExclusive"), "info");
              });
              if (info === null) return;
              if (!isStartWanted(store, start, prevTrack, true)) return;
              store.set(streamInfoAtom, info);
              store.set(isPlayingAtom, true);
              markPlaybackLoading(false);
              if (isLocalTrack(prevTrack))
                window.dispatchEvent(new Event(GAPLESS_REARM_EVENT));

              // Notify backend for scrobbling
              invoke("notify_track_started", {
                payload: buildTrackStartedPayload(
                  prevTrack,
                  true,
                  store.get(playbackSourceAtom),
                ),
              }).catch(() => {});
            } catch (error: any) {
              if (!isStartWanted(store, start, prevTrack, false)) return;
              // Rollback all state
              store.set(currentTrackAtom, current);
              store.set(queueAtom, savedQueue);
              store.set(originalQueueAtom, savedOriginalQueue);
              store.set(manualQueueAtom, savedManualQueue);
              console.error("Failed to play previous track:", error);
              store.set(isPlayingAtom, false);
              markPlaybackLoading(false);
              if (isNetworkError(error)) {
                checkNetworkError(error);
              } else if (isUnplayableError(error)) {
                showToast(i18n.t("common:trackUnavailable"), "info");
              } else {
                window.dispatchEvent(
                  new CustomEvent("playback-error", {
                    detail: extractPlaybackError(error),
                  }),
                );
              }
            }
          } else if (current) {
            await seekTo(0);
          }
        } else if (current) {
          await seekTo(0);
        }
      }
    } finally {
      playNextLockRef.current = false;
      if (localRemovals() !== removals) void removeLocalFromPlayback(store);
    }
  }, [store, showToast, seekTo]);

  const toggleShuffle = useCallback(() => {
    const current = store.get(shuffleAtom);
    if (!current) {
      // Turning ON: save current queue as original, then shuffle
      const queue = store.get(queueAtom);
      store.set(originalQueueAtom, queue);
      store.set(queueAtom, fisherYatesShuffle(queue));
      store.set(shuffleAtom, true);
    } else {
      // Turning OFF: restore original order (only tracks still in queue)
      const orig = store.get(originalQueueAtom);
      if (orig) {
        // Bug 7b fix: use _qid instead of .id for duplicate support
        const currentQids = new Set(store.get(queueAtom).map((t) => t._qid));
        store.set(
          queueAtom,
          orig.filter((t) => currentQids.has(t._qid)),
        );
      }
      store.set(originalQueueAtom, null);
      store.set(shuffleAtom, false);
    }
  }, [store]);

  const setShuffledQueue = useCallback(
    (
      tracks: Track[],
      options?: {
        source?: {
          type: string;
          id: string | number;
          name: string;
          image?: string;
          subtitle?: string;
          mixType?: string;
          radioOf?: RadioOf;
          allTracks: Track[];
        };
        albumMode?: boolean;
        clearManual?: boolean;
      },
    ) => {
      bumpQueueEpoch();
      const prefs = readContentPrefs(store);
      const eligible = tracks.filter((t) => !isContentBlocked(t, prefs));
      const stamped = stampQids(eligible.map(normalizeTrack));
      if (options?.clearManual) store.set(manualQueueAtom, []);
      store.set(contextSourceAtom, null);
      const shuffleOn = store.get(shuffleAtom);
      store.set(originalQueueAtom, shuffleOn ? stamped : null);
      store.set(queueAtom, fisherYatesShuffle(stamped));
      store.set(useTrackGainAtom, !options?.albumMode);
      store.set(
        playbackSourceAtom,
        options?.source
          ? {
              type: options.source.type,
              id: options.source.id,
              name: options.source.name,
              image: options.source.image,
              subtitle: options.source.subtitle,
              mixType: options.source.mixType,
              radioOf: options.source.radioOf,
              tracks: stampQids(options.source.allTracks.map(normalizeTrack)),
            }
          : null,
      );
    },
    [store, bumpQueueEpoch],
  );

  const playFromQueue = useCallback(
    async (index: number) => {
      const manual = store.get(manualQueueAtom);
      const queue = store.get(queueAtom);
      if (index < 0 || index >= manual.length + queue.length) return;

      let track: Track;
      if (index < manual.length) {
        track = manual[index];
      } else {
        track = queue[index - manual.length];
      }
      if (isTrackUnavailable(track)) {
        showToast(i18n.t("common:trackUnavailable"), "info");
        return;
      }
      const blocked = contentBlockReason(track, readContentPrefs(store));
      if (blocked) {
        showToast(blockedMessage(blocked), "info");
        return;
      }
      // Explicit user action — clear the skip-loop counter.
      store.set(consecutiveFailCountAtom, 0);
      if (index < manual.length) {
        store.set(
          manualQueueAtom,
          manual.filter((_, i) => i !== index),
        );
      } else {
        const ctxIndex = index - manual.length;
        store.set(
          queueAtom,
          queue.filter((_, i) => i !== ctxIndex),
        );
        const orig = store.get(originalQueueAtom);
        if (orig) {
          store.set(
            originalQueueAtom,
            orig.filter((t) => t._qid !== track._qid),
          );
        }
      }
      await playTrack(track, { retryOnRateLimit: true });
    },
    [store, playTrack, showToast],
  );

  const playFromSource = useCallback(
    async (
      track: Track,
      allTracks: Track[],
      options?: {
        source?: {
          type: string;
          id: string | number;
          name: string;
          image?: string;
          subtitle?: string;
          mixType?: string;
          radioOf?: RadioOf;
          allTracks: Track[];
        };
        albumMode?: boolean;
      },
    ) => {
      const prefs = readContentPrefs(store);
      const blocked = contentBlockReason(track, prefs);
      if (blocked) {
        showToast(blockedMessage(blocked), "info");
        return;
      }
      const eligible = allTracks.filter((t) => !isContentBlocked(t, prefs));
      const idx = eligible.findIndex((t) => t.id === track.id);
      const rest =
        idx >= 0
          ? [...eligible.slice(idx + 1), ...eligible.slice(0, idx)]
          : eligible.filter((t) => t.id !== track.id);
      if (store.get(shuffleAtom)) {
        setShuffledQueue(rest, options);
      } else {
        setQueueTracks(rest, options);
      }
      store.set(consecutiveFailCountAtom, 0);
      const result = await playTrack(track, {
        retryOnRateLimit: true,
        contextFirst: true,
      });
      if (!result.ok && result.reason === "unplayable") {
        // First track was unavailable. Engage skip-loop on rest.
        await playNext({ explicit: true, contextFirst: true });
      }
    },
    [store, playTrack, setQueueTracks, setShuffledQueue, playNext, showToast],
  );

  const playAllFromSource = useCallback(
    async (
      allTracks: Track[],
      options?: {
        source?: {
          type: string;
          id: string | number;
          name: string;
          image?: string;
          subtitle?: string;
          mixType?: string;
          radioOf?: RadioOf;
          allTracks: Track[];
        };
        albumMode?: boolean;
        shuffle?: boolean;
      },
    ): Promise<boolean> => {
      const prefs = readContentPrefs(store);
      const eligible = allTracks.filter(
        (t) => !isTrackUnavailable(t) && !isContentBlocked(t, prefs),
      );
      if (eligible.length === 0) return false;
      store.set(consecutiveFailCountAtom, 0);
      const queueOptions = {
        ...options,
        clearManual: !MANUAL_QUEUE_KEEPING_SOURCES.has(
          options?.source?.type ?? "",
        ),
      };
      let first: Track;
      if (options?.shuffle || store.get(shuffleAtom)) {
        const firstIdx = Math.floor(Math.random() * eligible.length);
        first = eligible[firstIdx];
        const rest = eligible.filter((_, i) => i !== firstIdx);
        setShuffledQueue(rest, queueOptions);
      } else {
        const [head, ...rest] = eligible;
        first = head;
        setQueueTracks(rest, queueOptions);
      }
      const result = await playTrack(first, {
        retryOnRateLimit: true,
        contextFirst: true,
      });
      if (!result.ok && result.reason === "unplayable") {
        await playNext({ explicit: true, contextFirst: true });
      }
      return true;
    },
    [store, playTrack, setQueueTracks, setShuffledQueue, playNext],
  );

  const clearQueue = useCallback(() => {
    cancelPendingResume();
    bumpQueueEpoch();
    store.set(queueAtom, []);
    store.set(manualQueueAtom, []);
    store.set(originalQueueAtom, null);
    store.set(playbackSourceAtom, null);
    store.set(contextSourceAtom, null);
  }, [store, bumpQueueEpoch]);

  return {
    playTrack,
    pauseTrack,
    resumeTrack,
    togglePlayPause,
    setVolume,
    setVolumeNormalization,
    setBitPerfect,
    seekTo,
    queueMany,
    addToQueue,
    playNextInQueue,
    setQueueTracks,
    playSingle,
    appendToQueue,
    removeFromQueue,
    playFromQueue,
    clearQueue,
    playNext,
    playPrevious,
    toggleShuffle,
    setShuffledQueue,
    playFromSource,
    playAllFromSource,
    predictNextTrack,
    advanceToTrack,
    playNextLockRef,
    playGenerationRef,
    autoplayIdsRef,
  };
}
