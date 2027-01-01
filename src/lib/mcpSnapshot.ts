import type { Track } from "../types";
import { getTrackArtistDisplay, UNKNOWN_ARTIST } from "../utils/itemHelpers";
import { isLocalTrack } from "./localTracks";

type NowPlayingSnapshot = {
  trackId: number | null;
  title: string;
  artist: string;
  album: string | null;
  durationSeconds: number;
  positionSeconds: number;
  isPlaying: boolean;
  local?: true;
};

type QueueTrackSnapshot = {
  id: number;
  title: string;
  artist: string;
  local?: true;
};

const localMark = (track: Track) =>
  isLocalTrack(track) ? { local: true as const } : {};

/** What MCP clients are told about playback. */
export function playbackSnapshot(
  currentTrack: Track | null,
  isPlaying: boolean,
  positionSeconds: number,
  upNext: Track[],
): { nowPlaying: NowPlayingSnapshot | null; queue: QueueTrackSnapshot[] } {
  return {
    nowPlaying: currentTrack
      ? {
          trackId: currentTrack.id ?? null,
          title: currentTrack.title ?? "",
          artist: getTrackArtistDisplay(currentTrack, UNKNOWN_ARTIST),
          album: currentTrack.album?.title ?? null,
          durationSeconds: currentTrack.duration ?? 0,
          positionSeconds,
          isPlaying,
          ...localMark(currentTrack),
        }
      : null,
    queue: upNext.slice(0, 50).map((t) => ({
      id: t.id,
      title: t.title ?? "",
      artist: getTrackArtistDisplay(t, UNKNOWN_ARTIST),
      ...localMark(t),
    })),
  };
}
