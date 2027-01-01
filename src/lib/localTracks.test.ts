import { afterEach, describe, expect, it } from "vitest";
import { loadLanguage } from "../i18n";
import type { Track } from "../types";
import { setFormatLocale } from "./localeFormat";
import { localAlbum } from "./localLibrary.fixture";
import {
  filterLocalAlbums,
  filterLocalSongs,
  isLocalId,
  isLocalTrack,
  localAlbumArtist,
  localAlbumSongs,
  localFormatLabel,
  songsOfLocalAlbums,
  sortLocalSongs,
} from "./localTracks";

let nextId = 2 ** 52;
const album = (id: number, title: string) => ({ id: 2 ** 52 + id, title });
const song = (title: string, over: Partial<Track> = {}): Track => ({
  id: nextId++,
  title,
  duration: 180,
  artist: { id: 0, name: "Artist" },
  ...over,
});
const by = (name: string) => ({ artist: { id: 0, name } });
const titles = (songs: Track[]) => songs.map((s) => s.title);

describe("isLocalId", () => {
  it("accepts only the reserved range", () => {
    expect(isLocalId(2 ** 52)).toBe(true);
    expect(isLocalId(Number.MAX_SAFE_INTEGER)).toBe(true);
    expect(isLocalId(2 ** 52 - 1)).toBe(false);
    expect(isLocalId(2 ** 53)).toBe(false);
  });

  it("accepts strings of plain decimal digits", () => {
    expect(isLocalId(String(2 ** 52))).toBe(true);
    expect(isLocalId(String(2 ** 52 - 1))).toBe(false);
    expect(isLocalId("0018a730b22362afee1db40a1f0d38")).toBe(false);
  });

  it.each([
    "0x10000000000000",
    "4503599627370496.0",
    "4.503599627370496e15",
    " 4503599627370496",
    "",
  ])("rejects the string %j", (id) => {
    expect(isLocalId(id)).toBe(false);
  });

  it("rejects a missing id", () => {
    expect(isLocalId(undefined)).toBe(false);
    expect(isLocalId(null)).toBe(false);
  });
});

describe("isLocalTrack", () => {
  it("checks the track's id", () => {
    expect(isLocalTrack({ id: 2 ** 52 })).toBe(true);
    expect(isLocalTrack({ id: 12345 })).toBe(false);
    expect(isLocalTrack(null)).toBe(false);
    expect(isLocalTrack(undefined)).toBe(false);
  });
});

describe("sortLocalSongs", () => {
  const artistAsc = { column: "ARTIST", direction: "ASC" } as const;

  it("orders by artist, album, disc, track number and title", () => {
    const first = { album: album(1, "First") };
    const songs = [
      song("b loose", by("Abba")),
      song("other artist", by("Zappa")),
      song("disc 2", { ...by("Abba"), ...first, volumeNumber: 2 }),
      song("ten", { ...by("Abba"), ...first, trackNumber: 10 }),
      song("two", { ...by("abba"), ...first, trackNumber: 2 }),
      song("Untitled 10", { ...by("Abba"), ...first }),
      song("Untitled 2", { ...by("Abba"), ...first }),
      song("later album", { ...by("Abba"), album: album(2, "Second") }),
      song("a loose", { ...by("Abba"), album: { id: 0, title: "" } }),
    ];
    const before = [...songs];
    expect(titles(sortLocalSongs(songs, artistAsc))).toEqual([
      "two",
      "ten",
      "Untitled 2",
      "Untitled 10",
      "disc 2",
      "later album",
      "a loose",
      "b loose",
      "other artist",
    ]);
    expect(songs).toEqual(before);
  });

  it("puts Track 2 before Track 10", () => {
    const songs = [song("Track 10"), song("Track 2")];
    for (const column of ["ARTIST", "NAME"] as const)
      expect(
        titles(sortLocalSongs(songs, { column, direction: "ASC" })),
      ).toEqual(["Track 2", "Track 10"]);
  });

  it("keeps albums in track order when the artist order is reversed", () => {
    const one = { album: album(1, "One") };
    const songs = [
      song("a1", { ...by("A"), ...one, trackNumber: 1 }),
      song("b2", { ...by("B"), ...one, trackNumber: 2 }),
      song("b1", { ...by("B"), ...one, trackNumber: 1 }),
    ];
    expect(
      titles(sortLocalSongs(songs, { column: "ARTIST", direction: "DESC" })),
    ).toEqual(["b1", "b2", "a1"]);
  });

  it("keeps albums with one name apart and compilations in track order", () => {
    const songs = [
      song("x2", { ...by("A"), album: album(1, "Hits"), trackNumber: 2 }),
      song("y1", { ...by("B"), album: album(2, "Hits"), trackNumber: 1 }),
      song("x1", { ...by("C"), album: album(1, "Hits"), trackNumber: 1 }),
      song("loose", { album: { id: 0, title: "" } }),
      song("last", { album: album(3, "Zoo") }),
    ];
    expect(
      titles(sortLocalSongs(songs, { column: "ALBUM", direction: "ASC" })),
    ).toEqual(["x1", "x2", "y1", "last", "loose"]);
    expect(
      titles(sortLocalSongs(songs, { column: "ALBUM", direction: "DESC" })),
    ).toEqual(["last", "x1", "x2", "y1", "loose"]);
  });

  it("sorts by format and length", () => {
    const local = (format: string) => ({ local: { format, tagged: true } });
    const songs = [
      song("mp3", { ...local("MP3"), duration: 90 }),
      song("flac", { ...local("FLAC"), duration: 1000 }),
    ];
    expect(
      titles(sortLocalSongs(songs, { column: "FORMAT", direction: "ASC" })),
    ).toEqual(["flac", "mp3"]);
    expect(
      titles(sortLocalSongs(songs, { column: "LENGTH", direction: "ASC" })),
    ).toEqual(["mp3", "flac"]);
  });

  it("sorts 20,000 songs in under 500 ms", () => {
    const songs = Array.from({ length: 20_000 }, (_, i) => {
      const n = (i * 7919) % 20_000;
      return song(`Track ${n}`, {
        ...by(`Artist ${n % 500}`),
        album: album(n % 2000, `Album ${n % 2000}`),
      });
    });
    const start = performance.now();
    sortLocalSongs(songs, artistAsc);
    expect(performance.now() - start).toBeLessThan(500);
  });
});

describe("filterLocalSongs", () => {
  const songs = [
    song("Beyoncé Interlude"),
    song("Halo", by("Beyoncé")),
    song("Intro", { album: album(1, "BEYONCÉ") }),
    song("Beyond", by("Someone")),
  ];

  it("finds title, artist and album whatever the accents and case", () => {
    const found = ["Beyoncé Interlude", "Halo", "Intro"];
    expect(titles(filterLocalSongs(songs, "beyonce"))).toEqual(found);
    expect(titles(filterLocalSongs(songs, " BEYONCÉ "))).toEqual(found);
    expect(filterLocalSongs(songs, "nothing")).toEqual([]);
  });

  it("returns the same array for a blank query", () => {
    expect(filterLocalSongs(songs, "")).toBe(songs);
    expect(filterLocalSongs(songs, "  ")).toBe(songs);
  });
});

describe("localAlbumSongs", () => {
  it("lists only that album by disc, track number and title", () => {
    const one = { album: album(1, "One") };
    const songs = [
      song("d2t1", { ...one, volumeNumber: 2, trackNumber: 1 }),
      song("b", one),
      song("elsewhere", { album: album(2, "Two"), trackNumber: 1 }),
      song("a", one),
      song("t10", { ...one, trackNumber: 10 }),
      song("loose"),
      song("t2", { ...one, volumeNumber: 1, trackNumber: 2 }),
    ];
    expect(titles(localAlbumSongs(songs, one.album.id))).toEqual([
      "t2",
      "t10",
      "a",
      "b",
      "d2t1",
    ]);
  });
});

describe("a song without an artist", () => {
  const songs = [
    song("named", by("Nina")),
    song("unnamed", { artist: undefined }),
    song("zed", by("Zed")),
  ];
  const byArtist = { column: "ARTIST", direction: "ASC" } as const;

  it("sorts where the text shown for it does", () => {
    expect(titles(sortLocalSongs(songs, byArtist, "Unknown Artist"))).toEqual([
      "named",
      "unnamed",
      "zed",
    ]);
    expect(
      titles(sortLocalSongs(songs, byArtist, "Artista desconocido")),
    ).toEqual(["unnamed", "named", "zed"]);
  });

  it("is found by that text", () => {
    expect(
      titles(filterLocalSongs(songs, "unknown", "Unknown Artist")),
    ).toEqual(["unnamed"]);
    expect(filterLocalSongs(songs, "unknown")).toEqual([]);
  });
});

describe("the backend's own artist names of an album", () => {
  const unknown = localAlbum({ title: "Tape", artist: "Unknown artist" });
  const various = localAlbum({ title: "Sampler", artist: "Various artists" });

  it("are shown and filtered in the app's language", async () => {
    expect(localAlbumArtist(unknown)).toBe("Unknown Artist");
    expect(localAlbumArtist(various)).toBe("Various artists");
    expect(localAlbumArtist(localAlbum())).toBe("Ada Winter");
    await loadLanguage("de");
    try {
      expect(localAlbumArtist(unknown)).toBe("Unbekannter Künstler");
      expect(localAlbumArtist(various)).toBe("Verschiedene Künstler");
      expect(filterLocalAlbums([unknown, various], "verschiedene")).toEqual([
        various,
      ]);
    } finally {
      await loadLanguage("en");
    }
  });
});

describe("localFormatLabel", () => {
  afterEach(() => setFormatLocale("en", []));

  it("writes the rate with the language's decimal sign", () => {
    expect(localFormatLabel("FLAC 16/44.1")).toBe("FLAC 16/44.1");
    setFormatLocale("de", []);
    expect(localFormatLabel("FLAC 16/44.1")).toBe("FLAC 16/44,1");
    expect(localFormatLabel("DSD 1/2822.4")).toBe("DSD 1/2822,4");
    expect(localFormatLabel("FLAC 24/96")).toBe("FLAC 24/96");
    expect(localFormatLabel("MP3 320")).toBe("MP3 320");
  });
});

describe("several albums", () => {
  const albums = [
    localAlbum({ id: 2 ** 52 + 2, title: "Été", artist: "Zed" }),
    localAlbum({ id: 2 ** 52 + 1, title: "Winter", artist: "Beyoncé" }),
  ];

  it("filters on title and artist, whatever the accents", () => {
    expect(filterLocalAlbums(albums, " ete ")).toEqual([albums[0]]);
    expect(filterLocalAlbums(albums, "BEYONCE")).toEqual([albums[1]]);
    expect(filterLocalAlbums(albums, "nothing")).toEqual([]);
    expect(filterLocalAlbums(albums, " ")).toBe(albums);
  });

  it("lists the songs album after album, each in track order", () => {
    const songs = [
      song("w2", { album: album(1, "Winter"), trackNumber: 2 }),
      song("loose"),
      song("e1", { album: album(2, "Été"), trackNumber: 1 }),
      song("other", { album: album(3, "Other") }),
      song("w1", { album: album(1, "Winter"), trackNumber: 1 }),
    ];
    expect(titles(songsOfLocalAlbums(songs, albums))).toEqual([
      "e1",
      "w1",
      "w2",
    ]);
  });
});
