import { useCallback, useEffect } from "react";
import { useStore } from "jotai";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { openUrl } from "@tauri-apps/plugin-opener";
import {
  castReceiverAtom,
  castTargetAtom,
  castVolumeControlAtom,
  localVolumeBeforeCastAtom,
  NO_CAST_VOLUME_CONTROL,
  type CastDevice,
} from "../atoms/cast";
import {
  currentTrackAtom,
  isPlayingAtom,
  userPausedAtom,
  volumeAtom,
} from "../atoms/playback";
import { useToast } from "../contexts/ToastContext";
import i18n from "../i18n";
import {
  currentResumePoint,
  getInterpolatedPosition,
  notifySeek,
  setResumePoint,
} from "../lib/playbackPosition";
import { usePlaybackActions } from "./usePlaybackActions";
import {
  disconnectCast,
  enqueueCastSwitch,
  restoreLocalVolume,
} from "../lib/castSwitch";
import { CAST_HELP_URL } from "../lib/projectLinks";
import type { Track } from "../types";

const CAST_STREAM_PORT = 5579;
const ERROR_TOAST_MS = 8000;

interface CastStatus {
  device: CastDevice | null;
  receiver: "sone" | "default" | null;
}

/** The playback the switch stopped. No position: the track had ended. */
interface StoppedPlayback {
  trackId: number | null;
  positionSecs: number | null;
}

interface CastConnected extends CastStatus {
  stopped: StoppedPlayback | null;
}

interface CastErrorPayload {
  kind: string;
  port?: number;
  /** Where the device was when it failed. */
  trackId?: number | null;
  positionSecs?: number | null;
}

interface CastVolumePayload {
  level: number | null;
  step?: number | null;
  fixed?: boolean;
}

/** The device failed at the stream, not the session: the music goes on here. */
const GOES_ON_HERE = new Set(["device_error", "unreachable"]);

// The device a cast_connect is in flight for, before it becomes the target.
let connecting: CastDevice | null = null;

function castErrorMessage(
  { kind, port }: CastErrorPayload,
  device: string,
): string {
  switch (kind) {
    case "unreachable":
      return i18n.t("player:cast.unreachable", {
        device,
        port: port ?? CAST_STREAM_PORT,
      });
    case "taken_over":
      return i18n.t("player:cast.takenOver", { device });
    case "device_error":
      return i18n.t("player:cast.trackFailed", { device });
    default:
      return i18n.t("player:cast.lost", { device });
  }
}

function playable(track: Track | null): Track | null {
  return track && track.itemType !== "video" ? track : null;
}

async function positionOf(track: Track): Promise<number> {
  const stopped = currentResumePoint();
  if (stopped?.trackId === track.id) return stopped.secs;
  try {
    return await invoke<number>("get_playback_position");
  } catch {
    return getInterpolatedPosition();
  }
}

export function useCastSwitch() {
  const store = useStore();
  const { showToast } = useToast();
  const { replayCurrentAt } = usePlaybackActions();

  const switchTo = useCallback(
    async (device: CastDevice | null) => {
      const from = store.get(castTargetAtom);
      if ((device?.id ?? null) === (from?.id ?? null)) return;

      const track = playable(store.get(currentTrackAtom));
      const position = track ? await positionOf(track) : 0;
      // The output switch stops playback; a paused track stays paused there.
      const hold = (held: Track, secs: number) => {
        setResumePoint(held.id, secs);
        store.set(isPlayingAtom, false);
      };
      // The connect can take a while: go on with what is current once it ends.
      const goOn = async (stopped: StoppedPlayback | null) => {
        const now = playable(store.get(currentTrackAtom));
        if (!now) return;
        let at: number;
        if (stopped) {
          // An ended track moves on by itself; another track's play is on its way.
          if (stopped.positionSecs === null || stopped.trackId !== now.id)
            return;
          at = stopped.positionSecs;
        } else {
          // Nothing played here: a track picked meanwhile is still loading.
          if (now.id !== track?.id) return;
          at = position;
        }
        if (store.get(isPlayingAtom)) await replayCurrentAt(at);
        else hold(now, at);
      };

      if (device) {
        if (!from) store.set(localVolumeBeforeCastAtom, store.get(volumeAtom));
        connecting = device;
        let status: CastConnected;
        try {
          status = await invoke<CastConnected>("cast_connect", {
            deviceId: device.id,
          });
        } catch (e) {
          console.error("Failed to connect to the cast device:", e);
          showToast(
            i18n.t("player:cast.connectFailed", { device: device.name }),
            "error",
          );
          store.set(castVolumeControlAtom, NO_CAST_VOLUME_CONTROL);
          if (from) {
            // The previous session ended and output is back on this computer.
            store.set(castTargetAtom, null);
            store.set(castReceiverAtom, null);
            await restoreLocalVolume(store);
            // A track started again here during the connect keeps playing.
            const now = playable(store.get(currentTrackAtom));
            const playingHere = await invoke<boolean>("is_audio_playing").catch(
              () => false,
            );
            if (track && now?.id === track.id && !playingHere) {
              hold(track, position);
            }
          } else {
            const saved = store.get(localVolumeBeforeCastAtom);
            if (saved !== null) store.set(volumeAtom, saved);
            store.set(localVolumeBeforeCastAtom, null);
          }
          return;
        } finally {
          connecting = null;
        }
        store.set(castTargetAtom, device);
        store.set(castReceiverAtom, status.receiver);
        await goOn(status.stopped);
      } else {
        await disconnectCast(store);
        await goOn(null);
      }
    },
    [store, showToast, replayCurrentAt],
  );

  const castTo = useCallback(
    (device: CastDevice | null): Promise<void> =>
      enqueueCastSwitch(() => switchTo(device)),
    [switchTo],
  );

  return { castTo };
}

export function useCastEvents() {
  const store = useStore();
  const { showToast } = useToast();
  const { castTo } = useCastSwitch();
  const { replayCurrentAt } = usePlaybackActions();

  // A reloaded webview picks up a session the backend still holds.
  useEffect(() => {
    invoke<CastStatus>("cast_status")
      .then((status) => {
        if (!status?.device || store.get(castTargetAtom)) return;
        store.set(castTargetAtom, status.device);
        store.set(castReceiverAtom, status.receiver);
      })
      .catch(() => {});
  }, [store]);

  useEffect(() => {
    const unVolume = listen<CastVolumePayload>("cast-volume", (e) => {
      if (!store.get(castTargetAtom) && !connecting) return;
      const { level, step = null, fixed = false } = e.payload;
      if (level != null) store.set(volumeAtom, level);
      store.set(castVolumeControlAtom, { step, fixed });
    });

    const unRestart = listen<{ positionSecs: number; trackId?: number | null }>(
      "cast-restart",
      (e) => {
        const track = playable(store.get(currentTrackAtom));
        if (!track) return;
        const { positionSecs: at, trackId } = e.payload;
        // For a track that is no longer current.
        if (trackId != null && trackId !== track.id) return;
        // Stopped (by an error, or a switch while paused): Play resumes there.
        const stopped =
          !store.get(isPlayingAtom) &&
          currentResumePoint()?.trackId === track.id;
        if (store.get(userPausedAtom) || stopped) {
          // Play starts the new stream there.
          setResumePoint(track.id, at);
          notifySeek(at);
          return;
        }
        void replayCurrentAt(at);
      },
    );

    const unPaused = listen<{ paused: boolean }>("cast-paused", (e) => {
      if (!store.get(castTargetAtom)) return;
      store.set(userPausedAtom, e.payload.paused);
      store.set(isPlayingAtom, !e.payload.paused);
    });

    const unError = listen<CastErrorPayload>("cast-error", (e) => {
      const device = store.get(castTargetAtom) ?? connecting;
      if (!device) return;
      const { kind, trackId, positionSecs } = e.payload;
      if (kind === "closed") {
        // The device closed SONE's app: idle too long, or stopped from elsewhere.
        showToast(i18n.t("player:cast.ended", { device: device.name }), "info");
      } else {
        showToast(
          castErrorMessage(e.payload, device.name),
          "error",
          ERROR_TOAST_MS,
          kind === "unreachable"
            ? {
                label: i18n.t("player:cast.help"),
                onClick: () => void openUrl(CAST_HELP_URL).catch(() => {}),
              }
            : undefined,
        );
      }
      if (GOES_ON_HERE.has(kind)) {
        // Playing or not, it goes on here from where the device was.
        const track = playable(store.get(currentTrackAtom));
        if (track && positionSecs != null && (trackId ?? track.id) === track.id)
          setResumePoint(track.id, positionSecs);
      } else {
        store.set(userPausedAtom, true);
        store.set(isPlayingAtom, false);
      }
      void castTo(null);
    });

    return () => {
      void unVolume.then((fn) => fn());
      void unRestart.then((fn) => fn());
      void unPaused.then((fn) => fn());
      void unError.then((fn) => fn());
    };
  }, [store, showToast, castTo, replayCurrentAt]);
}
