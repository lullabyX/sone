import type { ParseKeys } from "i18next";
import i18n from "../i18n";
import { formatDate } from "../lib/localeFormat";
import {
  getTidalImageUrl,
  getTidalArtistImageUrl,
  getTrackDisplayTitle,
  type DirectHitItem,
  type MediaItemType,
  type StreamInfo,
  type Track,
  type TidalVideo,
} from "../types";

/**
 * A favorite/search video as a queue-ready Track (itemType "video"), so it flows
 * through playFromSource/playAllFromSource exactly like an audio track — giving
 * video grids a full queue with working prev/next.
 */
export function videoToTrack(v: TidalVideo): Track {
  return {
    id: v.id,
    title: v.title,
    itemType: "video",
    imageId: v.imageId,
    duration: v.duration,
    explicit: v.explicit,
    artist: v.artist ?? v.artists?.[0],
    artists: v.artists,
  } as Track;
}

/**
 * Shared helpers for extracting data from raw Tidal API JSON items.
 * These handle both V1 (direct fields) and V2 (unwrapped from data.{}) formats.
 */

/**
 * Format stream details as a quality string, e.g. "24-BIT 192KHZ FLAC".
 * Returns "" when no stream info is available. Mirrors the Discord/MPRIS
 * quality_text the backend receives. SONE's own screens pass `formatKhz` for
 * the number to follow the app language.
 */
export function formatStreamQuality(
  info: StreamInfo | null,
  khz = (hz: number) => (hz / 1000).toFixed(hz % 1000 === 0 ? 0 : 1),
): string {
  if (!info) return "";
  const parts: string[] = [];
  if (info.bitDepth) parts.push(`${info.bitDepth}-BIT`);
  if (info.sampleRate) parts.push(`${khz(info.sampleRate)}KHZ`);
  if (info.codec) parts.push(info.codec.toUpperCase());
  return parts.join(" ");
}

/**
 * Artist avatar URL. Artist artwork and the legacy picture use the artist CDN
 * size set; `selectedAlbumCoverFallback` is an album cover UUID and uses the
 * album size set.
 * ArtistPage.tsx repeats this priority chain for progressive loading — keep both in sync.
 */
export function getArtistImage(item: any, size: number = 320): string {
  if (!item) return "";
  // `picture` first: some uploaders' `artworkId` 403s on the image CDN.
  const artistUuid = item.picture || item.artworkId;
  if (artistUuid) return getTidalArtistImageUrl(artistUuid, size);
  const albumFallback =
    item.selectedAlbumCoverFallback || item.albumCoverFallback;
  if (albumFallback) return getTidalImageUrl(albumFallback, size);
  return "";
}

export function getItemImage(item: any, size: number = 320): string {
  // MAGAZINE: imageURL is already a full URL — return as-is, no CDN builder.
  if (isMagazineItem(item)) {
    return getMagazineData(item)?.imageURL ?? "";
  }
  // DEEP_LINK: no image in payload.
  if (isDeepLinkItem(item)) {
    return "";
  }
  // Mix items: images.SMALL/MEDIUM/LARGE
  if (item.images) {
    if (typeof item.images === "object" && !Array.isArray(item.images)) {
      if (size <= 320 && item.images.SMALL?.url) return item.images.SMALL.url;
      if (size <= 640 && item.images.MEDIUM?.url) return item.images.MEDIUM.url;
      if (item.images.LARGE?.url) return item.images.LARGE.url;
      if (item.images.SMALL?.url) return item.images.SMALL.url;
    }
  }
  // V2 mix images (array of {url, width, height})
  if (
    item.mixImages &&
    Array.isArray(item.mixImages) &&
    item.mixImages.length > 0
  ) {
    return item.mixImages[0]?.url || "";
  }
  // V2 detail images
  if (
    item.detailImages &&
    typeof item.detailImages === "object" &&
    !Array.isArray(item.detailImages)
  ) {
    if (item.detailImages.MEDIUM?.url) return item.detailImages.MEDIUM.url;
    if (item.detailImages.SMALL?.url) return item.detailImages.SMALL.url;
  }
  if (
    item.detailMixImages &&
    Array.isArray(item.detailMixImages) &&
    item.detailMixImages.length > 0
  ) {
    return item.detailMixImages[0]?.url || "";
  }
  // Album/playlist cover UUID
  if (item.cover) return getTidalImageUrl(item.cover, size);
  if (item.squareImage) return getTidalImageUrl(item.squareImage, size);
  if (item.image) return getTidalImageUrl(item.image, size);
  // Artist artwork / picture / album-cover fallback (320: the artist size
  // every picture has)
  const artistImage = getArtistImage(item, Math.min(size, 320));
  if (artistImage) return artistImage;
  // Nested album cover
  if (item.album?.cover) return getTidalImageUrl(item.album.cover, size);
  // V2 imageUrl direct
  if (item.imageUrl) return item.imageUrl;
  // Video items
  if (item.imageId) return getTidalImageUrl(item.imageId, size);
  if (item.imagePath)
    return `https://resources.tidal.com/images/${item.imagePath.replace(
      /-/g,
      "/",
    )}/${size}x${size}.jpg`;
  return "";
}

export function getItemTitle(item: any): string {
  if (isMagazineItem(item)) {
    return getMagazineData(item)?.shortHeader ?? "";
  }
  if (isDeepLinkItem(item)) {
    return item.data?.title ?? item.title ?? "";
  }
  if (item.title) return item.title;
  if (item.name) return item.name;
  if (item.titleTextInfo?.text) return item.titleTextInfo.text;
  return "";
}

export function playlistCountLabel(
  numberOfTracks?: number,
  numberOfVideos?: number,
): string {
  const t = numberOfTracks ?? 0;
  const v = numberOfVideos ?? 0;
  const parts: string[] = [];
  if (v > 0) parts.push(i18n.t("common:playlistCount.videos", { count: v }));
  if (t > 0 || v <= 0)
    parts.push(
      i18n.t("common:playlistCount.tracks", { count: Math.max(0, t) }),
    );
  return parts.join(" · ");
}

export function getItemSubtitle(item: any, userId?: number): string {
  if (isMagazineItem(item)) {
    return getMagazineData(item)?.shortSubHeader ?? "";
  }
  if (item.subTitle) return item.subTitle;
  if (item.shortSubtitle) return item.shortSubtitle;
  if (item.subtitleTextInfo?.text) return item.subtitleTextInfo.text;
  if (item.subTitleTextInfo?.text) return item.subTitleTextInfo.text;
  if (item.shortSubtitleTextInfo?.text) return item.shortSubtitleTextInfo.text;
  if (item.artists && item.artists.length > 0)
    return item.artists.map((a: any) => a.name).join(", ");
  if (item.artist?.name) return item.artist.name;
  if (item.creator) {
    const creatorLabel =
      userId != null && item.creator.id === userId
        ? i18n.t("common:byYou")
        : item.creator.name
          ? i18n.t("common:byName", { name: item.creator.name })
          : item.creator.id === 0
            ? i18n.t("common:byName", { name: "TIDAL" })
            : undefined;
    const trackCount =
      item.numberOfTracks != null || item.numberOfVideos != null
        ? playlistCountLabel(item.numberOfTracks, item.numberOfVideos)
        : undefined;
    const parts = [creatorLabel, trackCount].filter(Boolean);
    if (parts.length > 0) return parts.join(" · ");
  }
  if (item.description) return item.description;
  return "";
}

const RELEASE_TYPE_KEYS: Record<string, ParseKeys> = {
  ALBUM: "media.album",
  EP: "media.ep",
  SINGLE: "media.single",
};

/** Album card subtitle on an artist's pages: "2026 · Album", or
 *  "Various Artists · 2026" when the artist only appears on it. */
export function getArtistAlbumSubtitle(
  item: any,
  artistId: number,
): string | undefined {
  const year = /^\d{4}/.exec(item?.releaseDate ?? "")?.[0];
  if (!year) return undefined;
  const artists: any[] = item.artists ?? (item.artist ? [item.artist] : []);
  if (artists.length > 0 && !artists.some((a) => a.id === artistId)) {
    return `${artists.map((a) => a.name).join(", ")} · ${year}`;
  }
  const key = RELEASE_TYPE_KEYS[item.type];
  return key ? `${year} · ${i18n.t(key)}` : year;
}

export function getItemId(item: any): string {
  if (isMagazineItem(item)) {
    const d = getMagazineData(item);
    return d?.artifactId ?? String(d?.id ?? "");
  }
  if (isDeepLinkItem(item)) {
    return String(item.data?.id ?? item.data?.url ?? item.id ?? item.url ?? "");
  }
  return (
    item.id?.toString() ||
    item.uuid ||
    item.mixId ||
    item.apiPath ||
    Math.random().toString(36)
  );
}

/** @public */
export function getItemType(item: any): string {
  return item._itemType || item.type || "";
}

export function isArtistItem(item: any, sectionType?: string): boolean {
  return (
    sectionType === "ARTIST_LIST" ||
    getItemType(item) === "ARTIST" ||
    (item.picture !== undefined &&
      !item.cover &&
      !item.album &&
      !item.images &&
      !item.mixType)
  );
}

export function isTrackItem(item: any, sectionType?: string): boolean {
  return (
    sectionType === "TRACK_LIST" ||
    getItemType(item) === "TRACK" ||
    (item.duration !== undefined &&
      (item.artist !== undefined || item.artists !== undefined) &&
      item.album !== undefined)
  );
}

export function isMixItem(item: any, sectionType?: string): boolean {
  return (
    sectionType === "MIX_LIST" ||
    getItemType(item) === "MIX" ||
    item.mixType !== undefined ||
    item.mixImages !== undefined
  );
}

export function isMagazineItem(item: any): boolean {
  return item?.type === "MAGAZINE" || item?._itemType === "MAGAZINE";
}

/**
 * A magazine card's fields. Feed sections arrive flattened by the backend
 * (`data` merged up, `type` is then the artifact type); a raw item still has
 * them under `data`.
 */
export function getMagazineData(item: any): any {
  return item?.data ?? item;
}

export function isDeepLinkItem(item: any): boolean {
  return item?.type === "DEEP_LINK" || item?._itemType === "DEEP_LINK";
}

/** A deep link's target; flat (backend-unwrapped) or still `{data}`-wrapped. */
export function getDeepLinkUrl(item: any): string {
  const d = item?.data ?? item;
  return d?.url ?? d?.id ?? "";
}

/** A deep link that points at a web page rather than an in-app route. */
export function isExternalDeepLink(item: any): boolean {
  return isDeepLinkItem(item) && /^https?:\/\//i.test(getDeepLinkUrl(item));
}

const TASK_URLS: Record<string, string> = {
  "tidal://pick-artists": "https://tidal.com/pick-artists",
  "https://api.tidal.com/v2/onboarding/tmm/migration":
    "https://offer.tidal.com/playlist/migration/26180fa2974a442282303354c30853f3",
};

/** Web page for a home onboarding task ("Choose your favorites", "Transfer your music"). */
export function getTaskUrl(item: any): string | undefined {
  if (item?._itemType !== "TASK" && item?.type !== "TASK") return undefined;
  const actions = (item?.data ?? item)?.actions;
  if (!Array.isArray(actions)) return undefined;
  for (const action of actions) {
    const url = TASK_URLS[action?.url];
    if (url) return url;
  }
  return undefined;
}

/** The yearly Rewind recap shortcut: an external page with no artwork. */
export function isRewindItem(item: any): boolean {
  if (!isExternalDeepLink(item)) return false;
  const d = item?.data ?? item;
  return (
    d?.id === "rewind_url" ||
    /^https?:\/\/rewind\.tidal\.com\//i.test(getDeepLinkUrl(item))
  );
}

export function getRewindYear(item: any): string | undefined {
  return (
    getDeepLinkUrl(item).match(/rewind\.tidal\.com\/(\d{4})\//i)?.[1] ??
    getItemTitle(item).match(/\b(\d{4})\b/)?.[1]
  );
}

/** The cover the yearly Rewind mix uses; only these three sizes exist. */
export function getRewindCoverUrl(year: string, size: number): string {
  const px = size <= 267 ? 267 : size <= 533 ? 533 : 1024;
  return `https://rewind.tidal.com/${year}/rewind_cover_${year}_${px}.jpg`;
}

export function isVideoItem(item: any, sectionType?: string): boolean {
  const t = getItemType(item);
  // v2 typed lists use "VIDEO"; the v1 catalog object uses "Music Video".
  return sectionType === "VIDEO_LIST" || t === "VIDEO" || t === "Music Video";
}

/** Detect the special "My Tracks" shortcut from Tidal's v2 feed. */
export function isMyTracksItem(item: any): boolean {
  if (
    typeof item?.id === "string" &&
    item.id === "tidal://my-collection/tracks"
  ) {
    return true;
  }
  if (isDeepLinkItem(item)) {
    const url = item.data?.url ?? item.data?.id;
    return url === "tidal://my-collection/tracks";
  }
  return (
    getItemTitle(item) === "My Tracks" &&
    !item.uuid &&
    !item.mixId &&
    !item.cover
  );
}

/** Convert a raw API item into a typed MediaItemType for playback/context menu use. */
export function buildMediaItem(
  item: any,
  sectionType?: string,
): MediaItemType | null {
  // A deep link is a navigation target, not media.
  if (isDeepLinkItem(item)) return null;
  // MAGAZINE promo card wraps a playlist artifact.
  if (isMagazineItem(item)) {
    const d = getMagazineData(item);
    if (d?.type === "PLAYLIST" && d?.artifactId) {
      return {
        type: "playlist",
        uuid: d.artifactId,
        title: d.shortHeader ?? "",
        image: d.imageURL,
      };
    }
    return null;
  }
  if (isVideoItem(item, sectionType)) {
    if (item.id != null) {
      return {
        type: "video",
        id: Number(item.id),
        title: item.title || getItemTitle(item),
        imageId: item.imageId,
        artist: item.artist?.name || item.artists?.[0]?.name,
        duration: item.duration,
        explicit: item.explicit,
      };
    }
    return null;
  }
  if (isMixItem(item, sectionType)) {
    const mixId = item.mixId || item.id?.toString();
    if (mixId) {
      return {
        type: "mix",
        mixId,
        title: getItemTitle(item),
        image: getItemImage(item),
        subtitle: getItemSubtitle(item),
      };
    }
  } else if (isArtistItem(item, sectionType)) {
    if (item.id) {
      return {
        type: "artist",
        id: item.id,
        name: item.name || getItemTitle(item),
        picture: item.picture,
      };
    }
  } else if (item.uuid) {
    return {
      type: "playlist",
      uuid: item.uuid,
      title: item.title || getItemTitle(item),
      image: item.squareImage || item.image,
      creatorName:
        item.creator?.name || (item.creator?.id === 0 ? "TIDAL" : undefined),
    };
  } else if (item.id && !isTrackItem(item, sectionType)) {
    return {
      type: "album",
      id: item.id,
      title: item.title || getItemTitle(item),
      cover: item.cover,
      artistName: item.artist?.name || item.artists?.[0]?.name,
    };
  }
  return null;
}

/** Cover image UUID for a track — videos carry `imageId`, not `album.cover`. */
export function trackCoverId(track: Track): string | undefined {
  return track.itemType === "video" ? track.imageId : track.album?.cover;
}

/** A search direct-hit / top-hit as a playable Track.
 *  The API returns a complete track entity on TRACKS hits, so prefer it — the
 *  flat `DirectHitItem` fields cannot express multiple artists, the explicit
 *  flag or the album's vibrantColor, and rebuilding from them loses all three.
 *  Falls back to the flat fields for a payload too partial to deserialize. */
export function buildTrackFromHit(hit: DirectHitItem): Track {
  if (hit.track) return hit.track;
  return {
    id: hit.id || 0,
    title: hit.title || "",
    duration: hit.duration || 0,
    artist: hit.artistName ? { id: 0, name: hit.artistName } : undefined,
    album: hit.albumId
      ? { id: hit.albumId, title: hit.albumTitle || "", cover: hit.albumCover }
      : undefined,
  };
}

/** A search VIDEOS top-hit as a queue-ready Track.
 *  Same reasoning as buildTrackFromHit: prefer the full video entity, whose
 *  artists[] and explicit flag the flat fields cannot express. */
export function buildVideoTrackFromHit(hit: DirectHitItem): Track {
  if (hit.video) return videoToTrack(hit.video);
  return {
    id: hit.id || 0,
    title: hit.title || "",
    itemType: "video",
    imageId: hit.image,
    duration: hit.duration || 0,
    artist: hit.artistName ? { id: 0, name: hit.artistName } : undefined,
  };
}

/** What scrobbles, MPRIS, the OBS overlay and MCP get for a missing artist. */
export const UNKNOWN_ARTIST = "Unknown Artist";

/** Return comma-separated artist names for a track (plain text, no links).
 *  artists[] wins over the singular `artist`, which is often just a backfilled
 *  copy of artists[0] and would collapse a collaboration to one name.
 *  Pass `fallback: ""` where an absent artist should render nothing, and
 *  `UNKNOWN_ARTIST` where the name leaves the app. */
export function getTrackArtistDisplay(
  track: {
    artist?: { name?: string };
    artists?: { name: string }[];
  },
  fallback = i18n.t("common:unknownArtist"),
): string {
  if (track.artists && track.artists.length > 0) {
    return track.artists.map((a) => a.name).join(", ");
  }
  return track.artist?.name || fallback;
}

/** The album's release date in numbers, for the credits. */
export function shortReleaseDate(track: Track | null): string | null {
  const date = track?.album?.releaseDate;
  if (!date) return null;
  return formatDate(new Date(date), {
    year: "numeric",
    month: "numeric",
    day: "numeric",
  });
}

/** The single primary artist to scrobble to Audioscrobbler providers (Last.fm/Libre.fm).
 *  The runtime artist field is `type` ("MAIN"/"FEATURED"); `artistType` is accepted as a
 *  fallback for the (inaccurate) TS interface. Discord/MPRIS/UI display are unaffected. */
export function getTrackPrimaryArtist(track: {
  artist?: { name?: string };
  artists?: { name: string; type?: string; artistType?: string }[];
}): string {
  if (track.artists && track.artists.length > 0) {
    const typeOf = (a: { type?: string; artistType?: string }) =>
      a.artistType ?? a.type;
    const main = track.artists.find((a) => typeOf(a) === "MAIN");
    return main?.name ?? track.artists[0].name;
  }
  return track.artist?.name || UNKNOWN_ARTIST;
}

/** Fills in the {track}, {artist} and {album} tags of a user's text. */
export function fillTrackTags(text: string, track: Track): string {
  const values: Record<string, string> = {
    "{track}": getTrackDisplayTitle(track),
    "{artist}": getTrackArtistDisplay(track),
    "{album}": track.album?.title ?? "",
  };
  // One pass, so a tag inside a song's name stays as it is.
  return text
    .replace(/\{(?:track|artist|album)\}/g, (tag) => values[tag])
    .trim();
}

/** Format artists with "ft." notation for Discord Rich Presence. */
export function getTrackArtistDiscordDisplay(track: {
  artist?: { name?: string };
  artists?: { name: string; artistType?: string }[];
}): string {
  if (!track.artists || track.artists.length === 0) {
    return track.artist?.name || UNKNOWN_ARTIST;
  }
  if (track.artists.length === 1) {
    return track.artists[0].name;
  }
  const main = track.artists.filter((a) => a.artistType === "MAIN");
  const featured = track.artists.filter((a) => a.artistType !== "MAIN");

  if (main.length === 0) {
    // No type info — fall back to comma-separated
    return track.artists.map((a) => a.name).join(", ");
  }

  const mainStr = main.map((a) => a.name).join(", ");
  if (featured.length === 0) return mainStr;

  const featStr =
    featured.length === 1
      ? featured[0].name
      : featured
          .slice(0, -1)
          .map((a) => a.name)
          .join(", ") +
        " & " +
        featured[featured.length - 1].name;

  return `${mainStr} ft. ${featStr}`;
}

const TIDAL_SHARE_BASE = "https://tidal.com";

/** Build a Tidal share URL for a track. */
export function getTrackShareUrl(trackId: number): string {
  return `${TIDAL_SHARE_BASE}/track/${trackId}/u`;
}

/** Build a Tidal share URL for a music video. */
export function getVideoShareUrl(videoId: number): string {
  return `${TIDAL_SHARE_BASE}/video/${videoId}`;
}

/** Build a Tidal share URL for a media item (album/playlist/mix/artist). */
export function getShareUrl(item: MediaItemType): string {
  switch (item.type) {
    case "album":
      return `${TIDAL_SHARE_BASE}/album/${item.id}`;
    case "playlist":
      return `${TIDAL_SHARE_BASE}/playlist/${item.uuid}`;
    case "mix":
      return `${TIDAL_SHARE_BASE}/mix/${item.mixId}`;
    case "artist":
      return `${TIDAL_SHARE_BASE}/artist/${item.id}`;
    case "video":
      return `${TIDAL_SHARE_BASE}/video/${item.id}`;
  }
}

export function folderSubtitle(count: number | undefined | null): string {
  if (count == null) return i18n.t("common:media.folder");
  return i18n.t("common:count.playlists", { count: Math.max(0, count) });
}

export type AudioQualityTier = "max" | "hifi" | "high";

export function getAudioQualityBadge(
  audioQuality: string | undefined,
): { label: string; tier: AudioQualityTier } | null {
  if (!audioQuality) return null;
  switch (audioQuality) {
    case "HI_RES_LOSSLESS":
    case "HI_RES":
      return { label: "HI-RES LOSSLESS", tier: "max" };
    case "LOSSLESS":
      return { label: "LOSSLESS", tier: "hifi" };
    case "LOW":
      return { label: "LOW", tier: "high" };
    default:
      return { label: "HIGH", tier: "high" };
  }
}

export function getMediaQualityBadge(
  mediaMetadata: { tags?: string[] } | undefined,
  audioQuality: string | undefined,
): { label: string; tier: AudioQualityTier } | null {
  const tags = mediaMetadata?.tags;
  if (tags?.includes("HIRES_LOSSLESS")) {
    return { label: "HI-RES LOSSLESS", tier: "max" };
  }
  if (tags?.includes("LOSSLESS")) {
    return { label: "LOSSLESS", tier: "hifi" };
  }
  return getAudioQualityBadge(audioQuality);
}

export function formatTotalDuration(seconds: number): string {
  const hours = Math.floor(seconds / 3600);
  const mins = Math.floor((seconds % 3600) / 60);
  const secs = Math.floor(seconds % 60);
  if (hours > 0) {
    return `${hours}:${String(mins).padStart(2, "0")}:${String(secs).padStart(2, "0")}`;
  }
  return `${mins}:${String(secs).padStart(2, "0")}`;
}
