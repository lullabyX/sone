import type { ParseKeys } from "i18next";
import type { MediaItemType, Track } from "../types";

export type SaveForLaterType =
  | "tracks"
  | "albums"
  | "artists"
  | "playlists"
  | "videos";

export interface SaveForLaterRef {
  type: SaveForLaterType;
  id: string;
}

export type SavedKind =
  | "track"
  | "album"
  | "artist"
  | "playlist"
  | "mix"
  | "video";

/** `raw` is a v1-shaped card item, so MediaCard and buildMediaItem take it as is. */
export interface SavedItem {
  key: string;
  kind: SavedKind;
  addedAt: string;
  raw: any;
}

export interface RawSaveForLaterPage {
  data: any[];
  included: any[];
  nextCursor: string | null;
}

export const SAVE_FOR_LATER_FILTERS: {
  id: "all" | SavedKind;
  labelKey: ParseKeys;
}[] = [
  { id: "all", labelKey: "saveForLater.filterAll" },
  { id: "album", labelKey: "media.albums" },
  { id: "track", labelKey: "media.tracks" },
  { id: "artist", labelKey: "media.artists" },
  { id: "playlist", labelKey: "media.playlists" },
  { id: "mix", labelKey: "mixesAndRadio" },
  { id: "video", labelKey: "media.videos" },
];

export const KIND_LABEL_KEYS: Record<SavedKind, ParseKeys> = {
  album: "media.album",
  track: "media.track",
  artist: "media.artist",
  playlist: "media.playlist",
  mix: "media.mix",
  video: "media.video",
};

export function saveForLaterKey(ref: SaveForLaterRef): string {
  return `${ref.type}:${ref.id}`;
}

export function refFromKey(key: string): SaveForLaterRef {
  const i = key.indexOf(":");
  return { type: key.slice(0, i) as SaveForLaterType, id: key.slice(i + 1) };
}

export function refForMedia(item: MediaItemType): SaveForLaterRef | null {
  switch (item.type) {
    case "album":
      return { type: "albums", id: String(item.id) };
    case "playlist":
      return { type: "playlists", id: item.uuid };
    case "mix":
      return { type: "playlists", id: item.mixId };
    case "artist":
      return { type: "artists", id: String(item.id) };
    case "video":
      return { type: "videos", id: String(item.id) };
    default:
      return null;
  }
}

export function refForTrack(track: Track): SaveForLaterRef {
  return {
    type: track.itemType === "video" ? "videos" : "tracks",
    id: String(track.id),
  };
}

/** The v1 image UUID inside an artwork file href (path segments joined by `-`). */
export function artworkUuid(href: string): string | undefined {
  const m = /\/images\/([^/]+(?:\/[^/]+){4})\/\d+x\d+\.\w+(?:[?#].*)?$/.exec(
    href,
  );
  return m ? m[1].replace(/\//g, "-") : undefined;
}

export function isoDurationSeconds(iso: string | undefined): number {
  const m = iso
    ? /^P(?:(\d+)D)?(?:T(?:(\d+)H)?(?:(\d+)M)?(?:(\d+(?:\.\d+)?)S)?)?$/.exec(
        iso,
      )
    : null;
  if (!m) return 0;
  const [d, h, min, s] = m.slice(1).map((v) => Number(v ?? 0));
  return Math.round(d * 86400 + h * 3600 + min * 60 + s);
}

type Index = Map<string, any>;

const resourceKey = (type: string, id: string) => `${type}:${id}`;

function related(index: Index, res: any, rel: string): any[] {
  const refs: any[] = res?.relationships?.[rel]?.data ?? [];
  return refs
    .map((r) => index.get(resourceKey(r.type, r.id)))
    .filter((r) => r != null);
}

function artworkFiles(
  index: Index,
  res: any,
  rel: string,
): { href: string; width: number }[] {
  const artworks = related(index, res, rel);
  const artwork =
    artworks.find((a) => a.attributes?.mediaType === "IMAGE") ?? artworks[0];
  const files: any[] = artwork?.attributes?.files ?? [];
  return files
    .filter((f) => typeof f?.href === "string")
    .map((f) => ({ href: f.href, width: Number(f.meta?.width ?? 0) }))
    .sort((a, b) => a.width - b.width);
}

function artUuid(index: Index, res: any, rel: string): string | undefined {
  for (const file of artworkFiles(index, res, rel)) {
    const uuid = artworkUuid(file.href);
    if (uuid) return uuid;
  }
  return undefined;
}

function mixImages(index: Index, res: any) {
  const files = artworkFiles(index, res, "coverArt");
  if (files.length === 0) return undefined;
  const upTo = (max: number) =>
    [...files].reverse().find((f) => f.width <= max) ?? files[0];
  return {
    SMALL: { url: upTo(320).href },
    MEDIUM: { url: upTo(640).href },
    LARGE: { url: files[files.length - 1].href },
  };
}

function artistsOf(index: Index, res: any): { id: number; name: string }[] {
  return related(index, res, "artists").map((a) => ({
    id: Number(a.id),
    name: a.attributes?.name ?? "",
  }));
}

function toSaved(
  index: Index,
  ref: any,
  res: any,
): Omit<SavedItem, "key" | "addedAt"> | null {
  const attrs = res.attributes ?? {};
  if (ref.type !== "playlists" && !Number.isFinite(Number(res.id))) return null;
  switch (ref.type) {
    case "albums": {
      const artists = artistsOf(index, res);
      return {
        kind: "album",
        raw: {
          _itemType: "ALBUM",
          id: Number(res.id),
          title: attrs.title ?? "",
          cover: artUuid(index, res, "coverArt"),
          artists,
          artist: artists[0],
          explicit: !!attrs.explicit,
        },
      };
    }
    case "tracks": {
      const artists = artistsOf(index, res);
      const album = related(index, res, "albums")[0];
      return {
        kind: "track",
        raw: {
          _itemType: "TRACK",
          id: Number(res.id),
          title: attrs.title ?? "",
          duration: isoDurationSeconds(attrs.duration),
          artists,
          artist: artists[0],
          album: album
            ? {
                id: Number(album.id),
                title: album.attributes?.title ?? "",
                cover: artUuid(index, album, "coverArt"),
              }
            : undefined,
          explicit: !!attrs.explicit,
        },
      };
    }
    case "artists":
      return {
        kind: "artist",
        raw: {
          _itemType: "ARTIST",
          id: Number(res.id),
          name: attrs.name ?? "",
          picture: artUuid(index, res, "profileArt"),
        },
      };
    case "playlists":
      if (attrs.playlistType === "MIX") {
        return {
          kind: "mix",
          raw: {
            _itemType: "MIX",
            mixId: res.id,
            id: res.id,
            title: attrs.name ?? "",
            subTitle: attrs.description ?? "",
            images: mixImages(index, res),
          },
        };
      }
      return {
        kind: "playlist",
        raw: {
          _itemType: "PLAYLIST",
          uuid: res.id,
          title: attrs.name ?? "",
          description: attrs.description,
          squareImage: artUuid(index, res, "coverArt"),
          numberOfTracks: attrs.numberOfTrackItems,
          numberOfVideos: attrs.numberOfVideoItems,
          creator:
            attrs.playlistType === "EDITORIAL"
              ? { id: 0, name: "TIDAL" }
              : undefined,
        },
      };
    case "videos": {
      const artists = artistsOf(index, res);
      return {
        kind: "video",
        raw: {
          _itemType: "VIDEO",
          id: Number(res.id),
          title: attrs.title ?? "",
          imageId: artUuid(index, res, "thumbnailArt"),
          artists,
          artist: artists[0],
          duration: isoDurationSeconds(attrs.duration),
          explicit: !!attrs.explicit,
        },
      };
    }
    default:
      return null;
  }
}

export function parseSaveForLaterPage(raw: RawSaveForLaterPage): {
  items: SavedItem[];
  nextCursor: string | null;
} {
  const index: Index = new Map();
  for (const res of raw.included ?? []) {
    if (res?.type && res?.id != null)
      index.set(resourceKey(res.type, String(res.id)), res);
  }
  const items: SavedItem[] = [];
  for (const ref of raw.data ?? []) {
    if (!ref?.type || ref?.id == null) continue;
    const res = index.get(resourceKey(ref.type, String(ref.id)));
    if (!res) continue;
    const saved = toSaved(index, ref, res);
    if (!saved) continue;
    items.push({
      key: saveForLaterKey({ type: ref.type, id: String(ref.id) }),
      addedAt: ref.meta?.addedAt ?? "",
      ...saved,
    });
  }
  return { items, nextCursor: raw.nextCursor ?? null };
}
