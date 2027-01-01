import type { ManualTrackSource, PlaybackSource, Track } from "../types";
import { isLocalTrack } from "./localTracks";
import { isTrackUnavailable } from "./trackAvailability";

/**
 * Pure decision logic for gapless next-track prediction (extracted from
 * `predictNextTrack` in usePlaybackActions for unit-testing).
 *
 * Returns the track to pre-register for a gapless transition, or null when the
 * boundary must fall back to the per-track `track-finished → playNext` path:
 *   - repeat-one (repeat === 2) → null
 *   - head = manualHead ?? contextHead
 *   - null if no head, or the head is unavailable, content-blocked or a video.
 *   - null between a local and an online song: the backend refuses to join them.
 */
export function pickGaplessNext(args: {
  repeat: number;
  manualHead: Track | null;
  contextHead: Track | null;
  currentTrack?: Track | null;
  isBlocked?: (t: Track) => boolean;
}): Track | null {
  const { repeat, manualHead, contextHead, isBlocked } = args;
  const { currentTrack } = args;
  if (repeat === 2) return null; // repeat-one → EOS→playNext path
  const head = manualHead ?? contextHead ?? null;
  if (!head || isTrackUnavailable(head) || isBlocked?.(head)) return null; // drained by playNext
  if (head.itemType === "video") return null; // video → EOS→playNext path, no gapless
  if (currentTrack && isLocalTrack(currentTrack) !== isLocalTrack(head))
    return null;
  return head;
}

/**
 * The "Playing from" sources after a gapless advance, as `playNext` leaves
 * them: a manual track brings its own source and sets the collection aside,
 * and the collection's next track brings it back.
 */
export function sourcesAfterAdvance(args: {
  fromManualQueue: boolean;
  trackSource: ManualTrackSource | undefined;
  playbackSource: PlaybackSource | null;
  contextSource: PlaybackSource | null;
}): {
  playbackSource: PlaybackSource | null;
  contextSource: PlaybackSource | null;
} {
  const { fromManualQueue, trackSource, playbackSource, contextSource } = args;
  if (fromManualQueue) {
    if (!trackSource) return { playbackSource, contextSource };
    return {
      playbackSource: {
        type: trackSource.type,
        id: trackSource.id,
        name: trackSource.name,
        image: trackSource.image,
        subtitle: trackSource.subtitle,
        mixType: trackSource.mixType,
        radioOf: trackSource.radioOf,
        tracks: [],
      },
      contextSource: contextSource ?? playbackSource,
    };
  }
  if (contextSource)
    return { playbackSource: contextSource, contextSource: null };
  return { playbackSource, contextSource };
}
