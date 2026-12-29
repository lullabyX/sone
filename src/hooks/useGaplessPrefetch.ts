import { useCallback, useEffect, useRef } from "react";
import { useStore } from "jotai";
import { invoke } from "@tauri-apps/api/core";
import {
  manualQueueAtom,
  queueAtom,
  currentTrackAtom,
  repeatAtom,
  shuffleAtom,
  autoplayAtom,
  exclusiveModeAtom,
  bitPerfectAtom,
  gaplessAtom,
  useTrackGainAtom,
  volumeNormalizationAtom,
} from "../atoms/playback";
import { currentVideoAtom } from "../atoms/video";
import { PROXY_SAVED_EVENT } from "../atoms/proxy";
import { castTargetAtom } from "../atoms/cast";
import { trackMeta } from "../lib/castMeta";
import type { Track, StreamInfo } from "../types";

/** Re-arm the next track after the current one was rebuilt in place (a fresh
 *  pipeline holds no next track, while the prediction is unchanged). */
export const GAPLESS_REARM_EVENT = "sone:gapless-rearm";

export type PendingNext = {
  trackId: number;
  qid: string;
  track: Track;
  streamInfo: StreamInfo;
};

let cachedSupported: boolean | null = null;

const FAILURE_MEMO_MS = 10_000;

export function useGaplessPrefetch(
  predictNextTrack: () => Track | null,
  pendingNextRef: React.MutableRefObject<PendingNext | null>,
) {
  const store = useStore();
  const genRef = useRef(0);
  const inFlightRef = useRef(false);
  const queuedRef = useRef(false);
  const failedRef = useRef<{
    trackId: number;
    qid: string;
    until: number;
  } | null>(null);
  // Arm again even if the prediction matches the record. The record itself
  // stays: a failed re-arm leaves the backend holding that track.
  const staleRef = useRef(false);

  const clearSlot = useCallback(async () => {
    pendingNextRef.current = null;
    await invoke("clear_next_track").catch(() => {});
  }, [pendingNextRef]);

  const wantedNext = useCallback((): Track | null => {
    // Gate on currentTrack presence only — NOT isPlayingAtom. isPlaying flickers false during
    // device-busy retries and on every pause; gating on it would churn the slot (network round-trips,
    // gap-on-resume-near-end). A paused track's armed slot is harmless (concat can't switch its
    // active pad while paused — no EOS propagates), so leave it armed across pause/resume.
    // In exclusive modes the writer also holds the switch while paused.
    const enabled =
      store.get(gaplessAtom) &&
      !store.get(currentVideoAtom) && // a video is the current item → not audio-gapless
      !!store.get(currentTrackAtom) &&
      // The support probe is about concat, which only normal mode uses, and
      // casting always does.
      ((!store.get(castTargetAtom) &&
        (store.get(exclusiveModeAtom) || store.get(bitPerfectAtom))) ||
        cachedSupported);
    return enabled ? predictNextTrack() : null;
  }, [store, predictNextTrack]);

  const refresh = useCallback(async () => {
    const gen = ++genRef.current;
    if (cachedSupported === null) {
      cachedSupported = await invoke<boolean>("get_gapless_supported").catch(
        () => false,
      );
    }
    const next = wantedNext();
    if (!next) {
      await clearSlot();
      return;
    }
    const qid = next._qid ?? String(next.id);
    // C3 pre-IPC dedup: the backend already dedups attaches by track_id, but for normal
    // in-order listening the predicted next is stable for the whole track, so every debounced
    // subscription fire would otherwise repeat the IPC + a backend URL re-resolution. Skip the
    // round-trip when the predicted next is identical to what's already registered.
    // - both trackId AND qid unchanged → already prerolled, skip entirely.
    // - trackId same, qid changed → still invoke so the backend updates its stored qid (the
    //   backend only re-stamps its qid when we actually call set_next_track).
    // - trackId changed → invoke as usual (new track to preroll).
    if (
      !staleRef.current &&
      pendingNextRef.current &&
      pendingNextRef.current.trackId === next.id &&
      pendingNextRef.current.qid === qid
    ) {
      return;
    }
    // A track that just failed to resolve must not be retried on every queue
    // mutation — the background paginator writes queueAtom once per page, and
    // without this each page re-runs the full quality-tier cascade.
    const failed = failedRef.current;
    if (
      failed &&
      failed.trackId === next.id &&
      failed.qid === qid &&
      Date.now() < failed.until
    ) {
      // Another track still armed would play in its place.
      if (pendingNextRef.current && pendingNextRef.current.trackId !== next.id)
        await clearSlot();
      return;
    }
    // Coalesce rather than drop: with shuffle on, the predicted next genuinely
    // changes mid-flight, and a dropped refresh would leave the slot armed with
    // the wrong track until some later atom write.
    if (inFlightRef.current) {
      queuedRef.current = true;
      return;
    }
    inFlightRef.current = true;
    try {
      const info = await invoke<StreamInfo>("set_next_track", {
        trackId: next.id,
        qid,
        useTrackGain: store.get(useTrackGainAtom),
        meta: trackMeta(next),
      });
      // Superseded or not, the backend now holds this track.
      pendingNextRef.current = {
        trackId: next.id,
        qid,
        track: next,
        streamInfo: info,
      };
      staleRef.current = gen !== genRef.current;
      if (staleRef.current) {
        if (wantedNext()) queuedRef.current = true;
        else await clearSlot();
        return;
      }
      failedRef.current = null;
    } catch {
      if (gen !== genRef.current) {
        // With a next track wanted, the newer refresh has already queued itself.
        if (!wantedNext()) await clearSlot();
        return;
      }
      failedRef.current = {
        trackId: next.id,
        qid,
        until: Date.now() + FAILURE_MEMO_MS,
      };
      // The backend still holds whatever was armed before: fine if it is this
      // very track.
      if (pendingNextRef.current?.trackId !== next.id) await clearSlot();
    } finally {
      inFlightRef.current = false;
      if (queuedRef.current) {
        queuedRef.current = false;
        void refresh();
      }
    }
  }, [store, wantedNext, clearSlot, pendingNextRef]);

  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const refreshDebounced = useCallback(() => {
    if (timer.current) clearTimeout(timer.current);
    timer.current = setTimeout(() => void refresh(), 250);
  }, [refresh]);

  // Kill-switch changes refresh IMMEDIATELY (no debounce window for a stale arm).
  // `refresh()` already calls clearSlot() internally when !enabled, so a separate clearSlot()
  // here would only create a clear/set channel-reorder race — call refresh() alone.
  const refreshImmediate = useCallback(() => {
    void refresh();
  }, [refresh]);

  // A proxy save, an in-place replay, or a change of output, output mode or
  // volume normalization invalidates the slot rather than changing the prediction: the
  // backend drops the prepared track (opened under settings it no longer
  // holds), builds a fresh pipeline without one, or holds one with a stale gain,
  // and the predicted next track is exactly as it was, so the dedup in
  // `refresh` would skip the re-arm and leave the gap. Mark the record of what
  // is armed as stale, then re-arm immediately.
  const onSlotLost = useCallback(() => {
    staleRef.current = true;
    void refresh();
  }, [refresh]);

  // In normal mode the backend keeps the gain of a track it already holds.
  const onNormalizationChange = useCallback(() => {
    if (store.get(castTargetAtom)) return;
    if (store.get(exclusiveModeAtom) || store.get(bitPerfectAtom)) onSlotLost();
  }, [store, onSlotLost]);

  useEffect(() => {
    window.addEventListener(PROXY_SAVED_EVENT, onSlotLost);
    window.addEventListener(GAPLESS_REARM_EVENT, onSlotLost);
    return () => {
      window.removeEventListener(PROXY_SAVED_EVENT, onSlotLost);
      window.removeEventListener(GAPLESS_REARM_EVENT, onSlotLost);
    };
  }, [onSlotLost]);

  useEffect(() => {
    const subs = [
      store.sub(manualQueueAtom, refreshDebounced),
      store.sub(queueAtom, refreshDebounced),
      store.sub(currentTrackAtom, () => {
        failedRef.current = null;
        refreshDebounced();
      }),
      store.sub(repeatAtom, refreshDebounced),
      store.sub(shuffleAtom, refreshDebounced),
      store.sub(autoplayAtom, refreshDebounced),
      store.sub(exclusiveModeAtom, onSlotLost),
      store.sub(bitPerfectAtom, onSlotLost),
      store.sub(volumeNormalizationAtom, onNormalizationChange),
      store.sub(gaplessAtom, refreshImmediate),
      store.sub(castTargetAtom, onSlotLost),
    ];
    void refresh();
    return () => {
      if (timer.current) clearTimeout(timer.current);
      subs.forEach((u) => u());
    };
  }, [
    store,
    refresh,
    refreshDebounced,
    refreshImmediate,
    onSlotLost,
    onNormalizationChange,
  ]);
}
