import { afterEach, describe, it, expect } from "vitest";
import i18n from "../i18n";
import { formatKhz, setFormatLocale } from "../lib/localeFormat";
import type { DirectHitItem, Track } from "../types";
import {
  buildTrackFromHit,
  buildVideoTrackFromHit,
  fillTrackTags,
  getTrackArtistDisplay,
  getTrackPrimaryArtist,
  getTrackArtistDiscordDisplay,
  folderSubtitle,
  formatStreamQuality,
  playlistCountLabel,
  getAudioQualityBadge,
  getMediaQualityBadge,
  formatTotalDuration,
  getArtistImage,
  getItemImage,
  getItemTitle,
  getItemId,
  buildMediaItem,
  getArtistAlbumSubtitle,
  getDeepLinkUrl,
  isExternalDeepLink,
  isRewindItem,
  getRewindYear,
  getRewindCoverUrl,
  getTaskUrl,
  shortReleaseDate,
} from "./itemHelpers";

describe("formatStreamQuality", () => {
  const stream = { bitDepth: 24, sampleRate: 44100, codec: "flac" } as never;
  afterEach(() => setFormatLocale("en", []));

  it("is the same in every language for other programs", () => {
    setFormatLocale("de", []);
    expect(formatStreamQuality(stream)).toBe("24-BIT 44.1KHZ FLAC");
  });

  it("follows the app language on its own screens", () => {
    expect(formatStreamQuality(stream, formatKhz)).toBe("24-BIT 44.1KHZ FLAC");
    setFormatLocale("de", []);
    expect(formatStreamQuality(stream, formatKhz)).toBe("24-BIT 44,1KHZ FLAC");
  });
});

it("fills track tags once, leaving a tag in a song's name alone", () => {
  const track = {
    title: "{artist} & $&",
    artist: { name: "Band" },
    album: { title: "LP" },
  } as Track;
  expect(fillTrackTags("{track} / {artist} / {album} {x}", track)).toBe(
    "{artist} & $& / Band / LP {x}",
  );
});

describe("getTrackPrimaryArtist", () => {
  it("returns the first MAIN artist (runtime field is `type`)", () => {
    expect(
      getTrackPrimaryArtist({
        artists: [
          { name: "Main", type: "MAIN" },
          { name: "Featured", type: "FEATURED" },
        ],
      }),
    ).toBe("Main");
  });

  it("also accepts the `artistType` field name", () => {
    expect(
      getTrackPrimaryArtist({
        artists: [
          { name: "Feat", artistType: "FEATURED" },
          { name: "Main", artistType: "MAIN" },
        ],
      }),
    ).toBe("Main");
  });

  it("falls back to the first artist when no MAIN type exists", () => {
    expect(
      getTrackPrimaryArtist({
        artists: [{ name: "First" }, { name: "Second" }],
      }),
    ).toBe("First");
  });

  it("falls back to the singular artist when artists[] is empty", () => {
    expect(
      getTrackPrimaryArtist({ artist: { name: "Solo" }, artists: [] }),
    ).toBe("Solo");
  });

  it("returns Unknown Artist when nothing is present", () => {
    expect(getTrackPrimaryArtist({})).toBe("Unknown Artist");
  });
});

describe("getAudioQualityBadge", () => {
  it("returns null when no quality is given", () => {
    expect(getAudioQualityBadge(undefined)).toBeNull();
    expect(getAudioQualityBadge("")).toBeNull();
  });

  it("maps hi-res lossless to the MAX tier with HI-RES LOSSLESS wording", () => {
    expect(getAudioQualityBadge("HI_RES_LOSSLESS")).toEqual({
      label: "HI-RES LOSSLESS",
      tier: "max",
    });
    expect(getAudioQualityBadge("HI_RES")).toEqual({
      label: "HI-RES LOSSLESS",
      tier: "max",
    });
  });

  it("maps lossless to the hifi tier", () => {
    expect(getAudioQualityBadge("LOSSLESS")).toEqual({
      label: "LOSSLESS",
      tier: "hifi",
    });
  });

  it("maps HIGH and LOW to the high tier with their own wording", () => {
    expect(getAudioQualityBadge("HIGH")).toEqual({
      label: "HIGH",
      tier: "high",
    });
    expect(getAudioQualityBadge("LOW")).toEqual({
      label: "LOW",
      tier: "high",
    });
  });
});

describe("formatTotalDuration", () => {
  it("formats durations under an hour as m:ss", () => {
    expect(formatTotalDuration(0)).toBe("0:00");
    expect(formatTotalDuration(59)).toBe("0:59");
    expect(formatTotalDuration(75)).toBe("1:15");
    expect(formatTotalDuration(2560)).toBe("42:40");
  });

  it("formats durations of an hour or more as h:mm:ss", () => {
    expect(formatTotalDuration(3600)).toBe("1:00:00");
    expect(formatTotalDuration(5073)).toBe("1:24:33");
  });
});

describe("getMediaQualityBadge", () => {
  it("prefers a HIRES_LOSSLESS tag over a LOSSLESS audioQuality", () => {
    expect(
      getMediaQualityBadge(
        { tags: ["LOSSLESS", "HIRES_LOSSLESS"] },
        "LOSSLESS",
      ),
    ).toEqual({ label: "HI-RES LOSSLESS", tier: "max" });
  });

  it("returns hifi for a LOSSLESS-only tag list", () => {
    expect(getMediaQualityBadge({ tags: ["LOSSLESS"] }, "LOSSLESS")).toEqual({
      label: "LOSSLESS",
      tier: "hifi",
    });
  });

  it("ignores non-quality tags like DOLBY_ATMOS", () => {
    expect(
      getMediaQualityBadge({ tags: ["LOSSLESS", "DOLBY_ATMOS"] }, "LOSSLESS"),
    ).toEqual({ label: "LOSSLESS", tier: "hifi" });
  });

  it("falls back to audioQuality when no recognized tags", () => {
    expect(getMediaQualityBadge(undefined, "HI_RES_LOSSLESS")).toEqual({
      label: "HI-RES LOSSLESS",
      tier: "max",
    });
    expect(getMediaQualityBadge({ tags: [] }, "HIGH")).toEqual({
      label: "HIGH",
      tier: "high",
    });
  });

  it("returns null when nothing is available", () => {
    expect(getMediaQualityBadge(undefined, undefined)).toBeNull();
  });
});

describe("getArtistImage", () => {
  it("prefers picture over artworkId and uses artist CDN sizes", () => {
    expect(
      getArtistImage({ artworkId: "aaaa-bbbb", picture: "cccc-dddd" }, 320),
    ).toBe("https://resources.tidal.com/images/cccc/dddd/320x320.jpg");
  });

  // Many artist pictures (lesser-known artists especially) have no 480 square.
  it("never asks for the 480 square, which many artist pictures lack", () => {
    expect(getArtistImage({ picture: "cccc-dddd" }, 480)).toBe(
      "https://resources.tidal.com/images/cccc/dddd/320x320.jpg",
    );
    expect(getArtistImage({ picture: "cccc-dddd" }, 400)).toBe(
      "https://resources.tidal.com/images/cccc/dddd/320x320.jpg",
    );
    expect(getArtistImage({ picture: "cccc-dddd" }, 750)).toBe(
      "https://resources.tidal.com/images/cccc/dddd/750x750.jpg",
    );
    // A large card asks getItemImage for 640; an artist card still gets 320.
    expect(getItemImage({ picture: "cccc-dddd" }, 640)).toBe(
      "https://resources.tidal.com/images/cccc/dddd/320x320.jpg",
    );
    expect(getArtistImage({ picture: "cccc-dddd" }, 160)).toBe(
      "https://resources.tidal.com/images/cccc/dddd/160x160.jpg",
    );
  });

  it("falls back to artworkId when there is no picture", () => {
    expect(getArtistImage({ picture: null, artworkId: "aaaa-bbbb" }, 320)).toBe(
      "https://resources.tidal.com/images/aaaa/bbbb/320x320.jpg",
    );
  });

  it("uses selectedAlbumCoverFallback with album CDN sizes when no artist artwork exists", () => {
    expect(
      getArtistImage(
        { picture: null, selectedAlbumCoverFallback: "eeee-ffff" },
        640,
      ),
    ).toBe("https://resources.tidal.com/images/eeee/ffff/640x640.jpg");
  });

  it("accepts the camelCased albumCoverFallback alias used by ArtistPageData", () => {
    expect(getArtistImage({ albumCoverFallback: "eeee-ffff" }, 320)).toBe(
      "https://resources.tidal.com/images/eeee/ffff/320x320.jpg",
    );
  });

  it("returns an empty string when the item has no image at all", () => {
    expect(getArtistImage({ id: 1, name: "Nobody" })).toBe("");
    expect(getArtistImage(null)).toBe("");
  });
});

describe("getItemImage artist fallback", () => {
  it("resolves an artist with no picture through the album fallback", () => {
    expect(
      getItemImage({
        id: 1,
        name: "CMA",
        picture: null,
        selectedAlbumCoverFallback: "eeee-ffff",
      }),
    ).toBe("https://resources.tidal.com/images/eeee/ffff/320x320.jpg");
  });

  it("still prefers an album cover for non-artist items", () => {
    expect(getItemImage({ cover: "1111-2222", picture: "3333-4444" })).toBe(
      "https://resources.tidal.com/images/1111/2222/320x320.jpg",
    );
  });
});

describe("deep-link items (v2 My Tracks shortcut)", () => {
  // The backend unwraps {type, data} and injects _itemType, so the runtime
  // item is flat. The wrapped shape still arrives from v1 payloads.
  const unwrapped = {
    _itemType: "DEEP_LINK",
    title: "My Tracks",
    id: "tidal://my-collection/tracks",
    url: "tidal://my-collection/tracks",
    externalUrl: false,
  };
  const wrapped = {
    type: "DEEP_LINK",
    data: {
      title: "My Tracks",
      id: "tidal://my-collection/tracks",
      url: "tidal://my-collection/tracks",
    },
  };

  it("reads the title from an unwrapped deep link", () => {
    expect(getItemTitle(unwrapped)).toBe("My Tracks");
  });

  it("still reads the title from a wrapped deep link", () => {
    expect(getItemTitle(wrapped)).toBe("My Tracks");
  });

  it("returns a stable id for an unwrapped deep link", () => {
    expect(getItemId(unwrapped)).toBe("tidal://my-collection/tracks");
  });

  it("returns a stable id for a wrapped deep link", () => {
    expect(getItemId(wrapped)).toBe("tidal://my-collection/tracks");
  });

  it("has no image for either shape", () => {
    expect(getItemImage(unwrapped)).toBe("");
    expect(getItemImage(wrapped)).toBe("");
  });

  it("is not playable media", () => {
    expect(buildMediaItem(unwrapped)).toBeNull();
    expect(buildMediaItem(wrapped)).toBeNull();
  });
});

describe("external deep links (Rewind shortcut)", () => {
  const rewind = {
    _itemType: "DEEP_LINK",
    externalUrl: true,
    id: "rewind_url",
    title: "Rewind 2026",
    url: "https://rewind.tidal.com/2026/abc?src=app&lang=en_US",
  };
  const myTracks = {
    _itemType: "DEEP_LINK",
    externalUrl: false,
    id: "tidal://my-collection/tracks",
    title: "My Tracks",
    url: "tidal://my-collection/tracks",
  };

  it("reads the url from a flat or wrapped deep link", () => {
    expect(getDeepLinkUrl(rewind)).toBe(rewind.url);
    expect(getDeepLinkUrl({ type: "DEEP_LINK", data: rewind })).toBe(
      rewind.url,
    );
  });

  it("treats only web urls as external", () => {
    expect(isExternalDeepLink(rewind)).toBe(true);
    expect(isExternalDeepLink(myTracks)).toBe(false);
  });

  it("recognises the Rewind shortcut and nothing else", () => {
    expect(isRewindItem(rewind)).toBe(true);
    expect(isRewindItem({ ...rewind, id: "other" })).toBe(true);
    expect(
      isRewindItem({ ...rewind, id: "other", url: "https://example.com/" }),
    ).toBe(false);
    expect(isRewindItem(myTracks)).toBe(false);
    expect(isRewindItem({ id: "rewind_url", title: "Rewind" })).toBe(false);
  });

  it("builds the yearly cover url from the link", () => {
    expect(getRewindYear(rewind)).toBe("2026");
    expect(getRewindCoverUrl("2026", 160)).toBe(
      "https://rewind.tidal.com/2026/rewind_cover_2026_267.jpg",
    );
    expect(getRewindCoverUrl("2026", 640)).toBe(
      "https://rewind.tidal.com/2026/rewind_cover_2026_1024.jpg",
    );
  });
});

describe("buildTrackFromHit", () => {
  // Shape captured from a real suggestions directHits TRACKS entry.
  const fullHit: DirectHitItem = {
    hitType: "TRACKS",
    id: 401317294,
    title: "tv off",
    duration: 221,
    artistName: "Kendrick Lamar",
    albumId: 401317276,
    albumTitle: "GNX",
    albumCover: "faef7f4f-e362-484b-a46b-4e633c2a1ca3",
    track: {
      id: 401317294,
      title: "tv off",
      duration: 221,
      explicit: true,
      artist: { id: 3816041, name: "Kendrick Lamar" },
      artists: [
        { id: 3816041, name: "Kendrick Lamar" },
        { id: 40179705, name: "Lefty Gunplay" },
      ],
      album: {
        id: 401317276,
        title: "GNX",
        cover: "faef7f4f-e362-484b-a46b-4e633c2a1ca3",
        vibrantColor: "#FFFFFF",
      },
    },
  };

  it("keeps every artist so the row can render them all", () => {
    const track = buildTrackFromHit(fullHit);
    expect(track.artists?.map((a) => a.name)).toEqual([
      "Kendrick Lamar",
      "Lefty Gunplay",
    ]);
    expect(getTrackArtistDisplay(track)).toBe("Kendrick Lamar, Lefty Gunplay");
  });

  it("keeps the explicit flag so the badge renders and the filter applies", () => {
    expect(buildTrackFromHit(fullHit).explicit).toBe(true);
  });

  it("keeps the album vibrantColor that drives the drawer gradient", () => {
    expect(buildTrackFromHit(fullHit).album?.vibrantColor).toBe("#FFFFFF");
  });

  it("falls back to the flat projection when no track entity is present", () => {
    const flat: DirectHitItem = { ...fullHit, track: undefined };
    const track = buildTrackFromHit(flat);
    expect(track.id).toBe(401317294);
    expect(track.title).toBe("tv off");
    expect(track.duration).toBe(221);
    expect(track.artist).toEqual({ id: 0, name: "Kendrick Lamar" });
    expect(track.album).toEqual({
      id: 401317276,
      title: "GNX",
      cover: "faef7f4f-e362-484b-a46b-4e633c2a1ca3",
    });
  });

  it("tolerates a hit with no album at all", () => {
    const bare: DirectHitItem = { hitType: "TRACKS", id: 7, title: "Bare" };
    const track = buildTrackFromHit(bare);
    expect(track.album).toBeUndefined();
    expect(track.artist).toBeUndefined();
    expect(track.duration).toBe(0);
  });
});

describe("buildVideoTrackFromHit", () => {
  const fullHit: DirectHitItem = {
    hitType: "VIDEOS",
    id: 12345678,
    title: "Not Like Us",
    duration: 274,
    image: "aabbccdd-1122-3344-5566-778899aabbcc",
    artistName: "Kendrick Lamar",
    video: {
      id: 12345678,
      title: "Not Like Us",
      duration: 274,
      imageId: "aabbccdd-1122-3344-5566-778899aabbcc",
      explicit: true,
      artists: [
        { id: 3816041, name: "Kendrick Lamar" },
        { id: 40179705, name: "Someone Else" },
      ],
    },
  };

  it("keeps every artist so the row can render them all", () => {
    const track = buildVideoTrackFromHit(fullHit);
    expect(getTrackArtistDisplay(track)).toBe("Kendrick Lamar, Someone Else");
  });

  it("keeps the explicit flag so the badge renders", () => {
    expect(buildVideoTrackFromHit(fullHit).explicit).toBe(true);
  });

  it("stays queue-ready as a video", () => {
    const track = buildVideoTrackFromHit(fullHit);
    expect(track.itemType).toBe("video");
    expect(track.imageId).toBe("aabbccdd-1122-3344-5566-778899aabbcc");
  });

  it("tolerates a video entity with no explicit flag", () => {
    const noExplicit: DirectHitItem = {
      ...fullHit,
      video: { ...fullHit.video!, explicit: undefined },
    };
    const track = buildVideoTrackFromHit(noExplicit);
    expect(track.explicit).toBeUndefined();
    expect(getTrackArtistDisplay(track)).toBe("Kendrick Lamar, Someone Else");
  });

  it("falls back to the flat projection when no video entity is present", () => {
    const flat: DirectHitItem = { ...fullHit, video: undefined };
    const track = buildVideoTrackFromHit(flat);
    expect(track.itemType).toBe("video");
    expect(track.id).toBe(12345678);
    expect(track.imageId).toBe("aabbccdd-1122-3344-5566-778899aabbcc");
    expect(track.duration).toBe(274);
    expect(track.artist).toEqual({ id: 0, name: "Kendrick Lamar" });
    expect(track.explicit).toBeUndefined();
  });
});

describe("getTrackArtistDisplay", () => {
  it("prefers artists[] over a backfilled singular artist", () => {
    expect(
      getTrackArtistDisplay({
        artist: { name: "Kendrick Lamar" },
        artists: [{ name: "Kendrick Lamar" }, { name: "Lefty Gunplay" }],
      }),
    ).toBe("Kendrick Lamar, Lefty Gunplay");
  });

  it("falls back to the singular artist when artists[] is empty", () => {
    expect(
      getTrackArtistDisplay({ artist: { name: "Solo" }, artists: [] }),
    ).toBe("Solo");
  });

  it("defaults to Unknown Artist", () => {
    expect(getTrackArtistDisplay({})).toBe("Unknown Artist");
  });

  it("honours an empty fallback so a caller can render nothing", () => {
    expect(getTrackArtistDisplay({}, "")).toBe("");
  });
});

describe("shortReleaseDate", () => {
  const released = (releaseDate?: string) =>
    ({ album: { id: 1, title: "A", releaseDate } }) as Track;
  afterEach(() => setFormatLocale("en", []));

  it("writes the date in the app language", () => {
    const track = released("2020-06-25T12:00:00");
    expect(shortReleaseDate(track)).toBe("6/25/2020");
    setFormatLocale("de", []);
    expect(shortReleaseDate(track)).toBe("25.6.2020");
  });

  it("is null without a date", () => {
    expect(shortReleaseDate(released())).toBeNull();
    expect(shortReleaseDate(null)).toBeNull();
  });
});

describe("magazine items", () => {
  const raw = {
    type: "MAGAZINE",
    data: {
      id: 1,
      imageURL: "https://resources.tidal.com/images/aa/bb/550x400.jpg",
      artifactId: "pl-uuid",
      type: "PLAYLIST",
      shortHeader: "Title",
      shortSubHeader: "Sub",
    },
  };
  // What a feed section actually delivers: `data` merged up by the backend.
  const flat = { ...raw.data, _itemType: "MAGAZINE" };

  it.each([
    ["raw", raw],
    ["flattened", flat],
  ])("reads the %s shape", (_label, item) => {
    expect(getItemImage(item)).toBe(raw.data.imageURL);
    expect(getItemTitle(item)).toBe("Title");
    expect(getItemId(item)).toBe("pl-uuid");
    expect(buildMediaItem(item)).toEqual({
      type: "playlist",
      uuid: "pl-uuid",
      title: "Title",
      image: raw.data.imageURL,
    });
  });
});

describe("getArtistAlbumSubtitle", () => {
  const own = (extra: object) => ({
    id: 1,
    artists: [{ id: 42, name: "HOOKUPS", main: true }],
    ...extra,
  });

  it("shows year and release type for the page artist's own albums", () => {
    expect(
      getArtistAlbumSubtitle(
        own({ releaseDate: "2026-06-28", type: "ALBUM" }),
        42,
      ),
    ).toBe("2026 · Album");
    expect(
      getArtistAlbumSubtitle(
        own({ releaseDate: "2024-04-29", type: "SINGLE" }),
        42,
      ),
    ).toBe("2024 · Single");
    expect(
      getArtistAlbumSubtitle(
        own({ releaseDate: "2026-05-22", type: "EP" }),
        42,
      ),
    ).toBe("2026 · EP");
  });

  it("keeps the year of a January 1st release in every timezone", () => {
    expect(
      getArtistAlbumSubtitle(
        own({ releaseDate: "1985-01-01", type: "ALBUM" }),
        42,
      ),
    ).toBe("1985 · Album");
  });

  it("names the album artist when the page artist only appears on it", () => {
    expect(
      getArtistAlbumSubtitle(
        {
          id: 2,
          releaseDate: "2026-09-11",
          type: "ALBUM",
          artists: [{ id: 2935, name: "Various Artists", main: true }],
        },
        42,
      ),
    ).toBe("Various Artists · 2026");
  });

  it("omits an unknown release type", () => {
    expect(getArtistAlbumSubtitle(own({ releaseDate: "2020-03-01" }), 42)).toBe(
      "2020",
    );
  });

  it("returns undefined without a release date so the default subtitle is used", () => {
    expect(getArtistAlbumSubtitle(own({ type: "ALBUM" }), 42)).toBeUndefined();
  });
});

describe("getTaskUrl", () => {
  const task = (url: string, type = "APP_NAVIGATION") => ({
    _itemType: "TASK",
    title: "t",
    actions: [{ type, url, variant: "PRIMARY", title: "" }],
  });

  it("opens pick-artists on the web", () => {
    expect(getTaskUrl(task("tidal://pick-artists"))).toBe(
      "https://tidal.com/pick-artists",
    );
  });

  it("opens the migration offer instead of the API endpoint", () => {
    expect(
      getTaskUrl(
        task(
          "https://api.tidal.com/v2/onboarding/tmm/migration",
          "EXTERNAL_URL",
        ),
      ),
    ).toBe(
      "https://offer.tidal.com/playlist/migration/26180fa2974a442282303354c30853f3",
    );
  });

  it("ignores unknown tasks and non-task items", () => {
    expect(getTaskUrl(task("tidal://something-else"))).toBeUndefined();
    expect(
      getTaskUrl({
        _itemType: "DEEP_LINK",
        actions: [{ url: "tidal://pick-artists" }],
      }),
    ).toBeUndefined();
  });
});

describe("count labels", () => {
  it("counts tracks and videos", () => {
    expect(playlistCountLabel(1)).toBe("1 Track");
    expect(playlistCountLabel(1200, 1)).toBe("1 Video · 1200 Tracks");
    expect(playlistCountLabel(0, 2)).toBe("2 Videos");
    expect(playlistCountLabel()).toBe("0 Tracks");
  });

  it("counts the playlists in a folder", () => {
    expect(folderSubtitle(null)).toBe("Folder");
    expect(folderSubtitle(1)).toBe("1 playlist");
    expect(folderSubtitle(-1)).toBe("0 playlists");
  });
});

describe("a missing artist in another language", () => {
  afterEach(async () => {
    await i18n.changeLanguage("en");
    i18n.removeResourceBundle("de", "common");
  });

  it("is translated on screen but not in scrobbles, Discord and MPRIS", async () => {
    i18n.addResourceBundle("de", "common", { unknownArtist: "Unbekannt" });
    await i18n.changeLanguage("de");
    expect(getTrackArtistDisplay({})).toBe("Unbekannt");
    expect(getTrackPrimaryArtist({})).toBe("Unknown Artist");
    expect(getTrackArtistDiscordDisplay({})).toBe("Unknown Artist");
  });
});
