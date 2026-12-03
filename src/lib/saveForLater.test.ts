import { describe, expect, it } from "vitest";
import type { Track } from "../types";
import { buildMediaItem, getItemImage } from "../utils/itemHelpers";
import {
  artworkUuid,
  isoDurationSeconds,
  parseSaveForLaterPage,
  refForMedia,
  refForTrack,
  saveForLaterKey,
  type RawSaveForLaterPage,
} from "./saveForLater";

const art = (id: string, uuidPath: string) => ({ id, type: "artworks", attributes: { mediaType: "IMAGE", files: [160, 320, 640].map((w) => ({ href: `https://resources.tidal.com/images/${uuidPath}/${w}x${w}.jpg`, meta: { width: w, height: w } })) } });
const raw: RawSaveForLaterPage = {
  nextCursor: "next1",
  data: [
    { id: "3bf73111-66a6-4441-9605-1bfdccdf43a0", type: "playlists", meta: { addedAt: "2026-12-03T13:48:04Z" } },
    { id: "464420492", type: "videos", meta: { addedAt: "2026-12-03T13:48:01Z" } },
    { id: "0018a730b22362afee1db40a1f0d38", type: "playlists", meta: { addedAt: "2026-12-03T13:47:37Z" } },
    { id: "282500342", type: "albums", meta: { addedAt: "2026-12-03T13:46:40Z" } },
    { id: "5386709", type: "artists", meta: { addedAt: "2026-12-03T13:46:33Z" } },
    { id: "360984222", type: "tracks", meta: { addedAt: "2026-12-03T13:46:26Z" } },
    { id: "999", type: "albums", meta: { addedAt: "2026-12-03T13:40:00Z" } }, // no included resource
  ],
  included: [
    { id: "3bf73111-66a6-4441-9605-1bfdccdf43a0", type: "playlists", attributes: { name: "Pop: RISING (Video)", playlistType: "EDITORIAL", numberOfTrackItems: 0, numberOfVideoItems: 75 }, relationships: { coverArt: { data: [{ id: "pa", type: "artworks" }] } } },
    { id: "464420492", type: "videos", attributes: { title: "Sweat", duration: "PT3M8S", explicit: false }, relationships: { artists: { data: [{ id: "11250", type: "artists" }] }, thumbnailArt: { data: [{ id: "va", type: "artworks" }] } } },
    { id: "0018a730b22362afee1db40a1f0d38", type: "playlists", attributes: { name: "Freesol", description: "Seven Lions", playlistType: "MIX" }, relationships: { coverArt: { data: [{ id: "ma", type: "artworks" }] } } },
    { id: "282500342", type: "albums", attributes: { title: "The Dark Side Of The Moon (50th Anniversary) [2023 Remaster]", explicit: true }, relationships: { artists: { data: [{ id: "9706", type: "artists" }] }, coverArt: { data: [{ id: "aa", type: "artworks" }] } } },
    { id: "5386709", type: "artists", attributes: { name: "Halsey" }, relationships: { profileArt: { data: [{ id: "ra", type: "artworks" }] } } },
    { id: "360984222", type: "tracks", attributes: { title: "Closer", duration: "PT4M6S", explicit: false }, relationships: { artists: { data: [{ id: "5386709", type: "artists" }, { id: "4818468", type: "artists" }] }, albums: { data: [{ id: "77", type: "albums" }] } } },
    { id: "77", type: "albums", attributes: { title: "Closer" }, relationships: { coverArt: { data: [{ id: "ta", type: "artworks" }] } } },
    { id: "11250", type: "artists", attributes: { name: "Melanie C" } },
    { id: "9706", type: "artists", attributes: { name: "Pink Floyd" } },
    { id: "4818468", type: "artists", attributes: { name: "The Chainsmokers" } },
    art("pa", "aa11aa11/bbbb/cccc/dddd/eeeeeeeeeeee"), art("va", "f00a6b6b/bca6/4d2a/8a78/5e143fb9b848"),
    art("ma", "11111111/2222/3333/4444/555555555555"), art("aa", "a1a1a1a1/b2b2/c3c3/d4d4/e5e5e5e5e5e5"),
    art("ra", "abcdabcd/abcd/abcd/abcd/abcdabcdabcd"), art("ta", "99999999/8888/7777/6666/555555555555"),
  ],
};

const parsed = () => parseSaveForLaterPage(raw);
const byKind = (kind: string) => parsed().items.find((i) => i.kind === kind)!;

describe("parseSaveForLaterPage", () => {
  it("parses one of each kind in order", () => {
    const { items, nextCursor } = parsed();
    expect(items.map((i) => i.kind)).toEqual(["playlist", "video", "mix", "album", "artist", "track"]);
    expect(nextCursor).toBe("next1");
  });

  it("skips items with no included resource", () => {
    expect(parsed().items.some((i) => i.key === "albums:999")).toBe(false);
  });

  it("maps album", () => {
    const { raw: a } = byKind("album");
    expect(a.id).toBe(282500342);
    expect(a.cover).toBe("a1a1a1a1-b2b2-c3c3-d4d4-e5e5e5e5e5e5");
    expect(a.artists[0].name).toBe("Pink Floyd");
    expect(a.explicit).toBe(true);
  });

  it("maps track with album cover", () => {
    const { raw: t } = byKind("track");
    expect(t.duration).toBe(246);
    expect(t.album.cover).toBe("99999999-8888-7777-6666-555555555555");
    expect(t.artists.map((a: { name: string }) => a.name)).toEqual(["Halsey", "The Chainsmokers"]);
  });

  it("maps mix", () => {
    const mix = byKind("mix");
    expect(mix.kind).toBe("mix");
    expect(mix.raw.mixId).toBe("0018a730b22362afee1db40a1f0d38");
    expect(mix.raw.subTitle).toBe("Seven Lions");
    expect(mix.raw.images.SMALL.url.endsWith("/320x320.jpg")).toBe(true);
    expect(mix.raw.images.MEDIUM.url.endsWith("/640x640.jpg")).toBe(true);
  });

  it("maps editorial playlist creator", () => {
    const { raw: p } = byKind("playlist");
    expect(p.creator).toEqual({ id: 0, name: "TIDAL" });
    expect(p.numberOfVideos).toBe(75);
  });

  it("maps artist picture", () => {
    expect(byKind("artist").raw.picture).toBe("abcdabcd-abcd-abcd-abcd-abcdabcdabcd");
  });

  it("maps video", () => {
    const { raw: v } = byKind("video");
    expect(v.imageId).toBe("f00a6b6b-bca6-4d2a-8a78-5e143fb9b848");
    expect(v.duration).toBe(188);
    expect(v.artist.name).toBe("Melanie C");
  });

  it("mix key matches refForMedia", () => {
    const ref = refForMedia({ type: "mix", mixId: "0018a730b22362afee1db40a1f0d38", title: "Freesol" })!;
    expect(byKind("mix").key).toBe(saveForLaterKey(ref));
  });
});

describe("refForTrack", () => {
  it("refForTrack maps playlist videos", () => {
    expect(refForTrack({ id: 5, itemType: "video" } as Track)).toEqual({ type: "videos", id: "5" });
    expect(refForTrack({ id: 5 } as Track)).toEqual({ type: "tracks", id: "5" });
  });
});

describe("isoDurationSeconds", () => {
  it("isoDurationSeconds", () => {
    expect(isoDurationSeconds("PT4M6S")).toBe(246);
    expect(isoDurationSeconds("PT1H2M3S")).toBe(3723);
    expect(isoDurationSeconds("PT42M56S")).toBe(2576);
    expect(isoDurationSeconds(undefined)).toBe(0);
  });
});

describe("artworkUuid", () => {
  it("artworkUuid", () => {
    expect(artworkUuid("https://resources.tidal.com/images/f00a6b6b/bca6/4d2a/8a78/5e143fb9b848/320x320.jpg")).toBe("f00a6b6b-bca6-4d2a-8a78-5e143fb9b848");
    expect(artworkUuid("https://example.com/x.jpg")).toBeUndefined();
  });
});

describe("compatibility with card helpers", () => {
  it("non-track keys round-trip through buildMediaItem and refForMedia", () => {
    const items = parsed().items.filter((i) => i.kind !== "track");
    expect(items).toHaveLength(5);
    for (const item of items) {
      expect(saveForLaterKey(refForMedia(buildMediaItem(item.raw)!)!)).toBe(item.key);
    }
  });

  it("every fixture item has an image", () => {
    for (const item of parsed().items) expect(getItemImage(item.raw)).not.toBe("");
  });
});

describe("edge cases", () => {
  const page = (data: any[], included: any[]): RawSaveForLaterPage => ({ data, included, nextCursor: null });
  const ref = (type: string, id: string) => ({ id, type, meta: { addedAt: "2026-12-03T00:00:00Z" } });

  it("keeps a track whose album is not included, without album", () => {
    const { items } = parseSaveForLaterPage(page([ref("tracks", "1")], [
      { id: "1", type: "tracks", attributes: { title: "T", duration: "PT1M" }, relationships: { albums: { data: [{ id: "2", type: "albums" }] } } },
    ]));
    expect(items).toHaveLength(1);
    expect(items[0].raw.album).toBeUndefined();
  });

  it("keeps an artist with no profileArt", () => {
    const { items } = parseSaveForLaterPage(page([ref("artists", "3")], [{ id: "3", type: "artists", attributes: { name: "A" } }]));
    expect(items).toHaveLength(1);
    expect(items[0].raw.picture).toBeUndefined();
  });

  it("keeps a mix with no coverArt", () => {
    const { items } = parseSaveForLaterPage(page([ref("playlists", "abc")], [
      { id: "abc", type: "playlists", attributes: { name: "M", playlistType: "MIX" } },
    ]));
    expect(items).toHaveLength(1);
    expect(items[0].kind).toBe("mix");
  });

  it("empty page", () => {
    expect(parseSaveForLaterPage(page([], []))).toEqual({ items: [], nextCursor: null });
  });

  it("skips a non-numeric album id", () => {
    const { items } = parseSaveForLaterPage(page([ref("albums", "x1")], [{ id: "x1", type: "albums", attributes: { title: "X" } }]));
    expect(items).toEqual([]);
  });

  it("passes playlist description through", () => {
    const { items } = parseSaveForLaterPage(page([ref("playlists", "u1")], [
      { id: "u1", type: "playlists", attributes: { name: "P", description: "Desc", playlistType: "USER" } },
    ]));
    expect(items[0].raw.description).toBe("Desc");
  });

  it("prefers an IMAGE artwork and the first parsable href", () => {
    const { items } = parseSaveForLaterPage(page([ref("albums", "5")], [
      { id: "5", type: "albums", attributes: { title: "A" }, relationships: { coverArt: { data: [{ id: "vid", type: "artworks" }, { id: "img", type: "artworks" }] } } },
      { id: "vid", type: "artworks", attributes: { mediaType: "VIDEO", files: [{ href: "https://resources.tidal.com/videos/11111111/2222/3333/4444/555555555555/80x80.mp4", meta: { width: 80, height: 80 } }] } },
      { id: "img", type: "artworks", attributes: { mediaType: "IMAGE", files: [
        { href: "https://example.com/tiny.jpg", meta: { width: 80, height: 80 } },
        { href: "https://resources.tidal.com/images/a1a1a1a1/b2b2/c3c3/d4d4/e5e5e5e5e5e5/320x320.jpg", meta: { width: 320, height: 320 } },
      ] } },
    ]));
    expect(items[0].raw.cover).toBe("a1a1a1a1-b2b2-c3c3-d4d4-e5e5e5e5e5e5");
  });
});
