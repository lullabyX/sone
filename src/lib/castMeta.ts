import { getTidalImageUrl, type Track } from "../types";

/** Mirrors the backend's cast `TrackMeta`. */
export interface TrackMeta {
  trackId: number;
  title: string;
  artist: string;
  album: string;
  albumId: number | null;
  artUrl: string | null;
}

export function trackMeta(track: Track): TrackMeta {
  const artist =
    track.artists && track.artists.length > 0
      ? track.artists.map((a) => a.name).join(", ")
      : (track.artist?.name ?? "");
  return {
    trackId: track.id,
    title: track.title,
    artist,
    album: track.album?.title ?? "",
    albumId: track.album?.id ?? null,
    artUrl: getTidalImageUrl(track.album?.cover, 640) || null,
  };
}
