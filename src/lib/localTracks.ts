import i18n from "../i18n";
import type { LocalAlbum, Track } from "../types";
import { formatFixed } from "./localeFormat";
import type { PlayableSource } from "./trackSources";

/** Mirrors LOCAL_ID_BASE in src-tauri/src/local/mod.rs — keep in sync. */
const LOCAL_ID_BASE = 2 ** 52;
const LOCAL_ID_END = 2 ** 53;

export const isLocalId = (id: number | string | null | undefined): boolean => {
  if (id == null) return false;
  if (typeof id === "string" && !/^\d+$/.test(id)) return false;
  const n = Number(id);
  return n >= LOCAL_ID_BASE && n < LOCAL_ID_END;
};

export const isLocalTrack = (t: { id: number } | null | undefined): boolean =>
  isLocalId(t?.id);

/** TrackList's column keys, plus FORMAT. */
export type LocalSort = {
  column: "NAME" | "ARTIST" | "ALBUM" | "FORMAT" | "LENGTH";
  direction: "ASC" | "DESC";
};

type Compare = (a: Track, b: Track) => number;

const collator = new Intl.Collator(undefined, {
  numeric: true,
  sensitivity: "base",
});

const byText =
  (text: (t: Track) => string | undefined): Compare =>
  (a, b) =>
    collator.compare(text(a) ?? "", text(b) ?? "");

const byNumber =
  (number: (t: Track) => number): Compare =>
  (a, b) =>
    number(a) - number(b);

/** Each comparison decides only where the ones before it see no difference. */
const inTurn =
  (...compares: Compare[]): Compare =>
  (a, b) => {
    for (const compare of compares) {
      const order = compare(a, b);
      if (order !== 0) return order;
    }
    return 0;
  };

const byTitle = byText((t) => t.title);
const byAlbumTitle = byText((t) => t.album?.title);
const withoutAlbumLast = byNumber((t) => (t.album?.id ? 0 : 1));

const inAlbum = inTurn(
  byNumber((t) => t.volumeNumber ?? 1),
  byNumber((t) => t.trackNumber ?? Number.MAX_SAFE_INTEGER),
  byTitle,
);
const byAlbum = inTurn(
  withoutAlbumLast,
  byAlbumTitle,
  // Two albums can share a title.
  byNumber((t) => t.album?.id ?? 0),
  inAlbum,
);

const BY_COLUMN: Record<Exclude<LocalSort["column"], "ARTIST">, Compare> = {
  NAME: byTitle,
  ALBUM: byAlbumTitle,
  FORMAT: byText((t) => t.local?.format),
  LENGTH: byNumber((t) => t.duration),
};

/** Only the column itself is reversed: albums stay in track order. A song
 *  without an artist goes where `unknownArtist`, the text shown for it, does. */
export function sortLocalSongs(
  songs: Track[],
  sort: LocalSort,
  unknownArtist = "",
): Track[] {
  const byArtist = byText((t) => t.artist?.name ?? unknownArtist);
  const ascending =
    sort.column === "ARTIST" ? byArtist : BY_COLUMN[sort.column];
  const byColumn: Compare =
    sort.direction === "ASC" ? ascending : (a, b) => ascending(b, a);
  const compare =
    sort.column === "ALBUM"
      ? inTurn(withoutAlbumLast, byColumn, byAlbum)
      : inTurn(byColumn, byArtist, byAlbum);
  return [...songs].sort(compare);
}

const fold = (text: string): string =>
  text.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase();

/** The same array for a blank query. */
function filterByText<T>(
  items: T[],
  query: string,
  texts: (item: T) => (string | undefined)[],
): T[] {
  const wanted = fold(query.trim());
  if (!wanted) return items;
  return items.filter((item) =>
    texts(item).some((text) => !!text && fold(text).includes(wanted)),
  );
}

export const filterLocalSongs = (
  songs: Track[],
  query: string,
  unknownArtist = "",
): Track[] =>
  filterByText(songs, query, (t) => [
    t.title,
    t.artist?.name ?? unknownArtist,
    t.album?.title,
  ]);

/** A song's format with the app language's decimal sign: "FLAC 16/44,1". */
export const localFormatLabel = (format: string): string =>
  format.replace(/\d+\.(\d+)/g, (rate, decimals: string) =>
    formatFixed(Number(rate), decimals.length),
  );

/** An album's artist as shown: the backend's own names for none and for
 *  several come in the app's language. */
export function localAlbumArtist(album: LocalAlbum): string {
  if (album.artist === "Unknown artist") return i18n.t("common:unknownArtist");
  if (album.artist === "Various artists")
    return i18n.t("common:variousArtists");
  return album.artist;
}

/** By artist as shown; albums of one artist keep the library's order. */
export const sortLocalAlbums = (albums: LocalAlbum[]): LocalAlbum[] =>
  [...albums].sort((a, b) =>
    collator.compare(localAlbumArtist(a), localAlbumArtist(b)),
  );

export const filterLocalAlbums = (
  albums: LocalAlbum[],
  query: string,
): LocalAlbum[] =>
  filterByText(albums, query, (a) => [a.title, localAlbumArtist(a)]);

export const localAlbumSongs = (songs: Track[], albumId: number): Track[] =>
  songs.filter((t) => t.album?.id === albumId).sort(inAlbum);

/** Album after album, in the order of `albums`. */
export function songsOfLocalAlbums(
  songs: Track[],
  albums: LocalAlbum[],
): Track[] {
  const places = new Map(albums.map((a, i) => [a.id, i]));
  const place = (t: Track) => places.get(t.album?.id ?? 0) ?? -1;
  return songs
    .filter((t) => place(t) >= 0)
    .sort(inTurn(byNumber(place), inAlbum));
}

export const localAlbumPlayable = (
  album: LocalAlbum,
  songs: Track[],
): PlayableSource => ({
  meta: {
    type: "local-album",
    id: album.id,
    name: album.title,
    image: album.cover,
  },
  loaded: songs,
  albumMode: true,
});
