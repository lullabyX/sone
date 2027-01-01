import { afterAll, beforeAll, describe, expect, it } from "vitest";
import i18n from "../i18n";
import { sourceLabel, type LabelledSource } from "./sourceLabel";

const label = (
  type: string,
  name: string,
  over: Partial<LabelledSource> = {},
) => sourceLabel({ type, id: "1", name, ...over });

beforeAll(async () => {
  i18n.addResourceBundle("de", "common", {
    lovedTracks: "Lieblingstitel",
    local: "Lokal",
    lovedVideos: "Lieblingsvideos",
    media: { playlist: "Playliste", artist: "Künstler", mix: "Mixtape" },
    saveForLater: { page: "Für später" },
    radio: {
      trackRadio: "Titelradio",
      trackTitle: "Radio zu „{{track}}“",
      artistTitle: "Radio von {{artist}}",
    },
  });
  i18n.addResourceBundle("de", "player", {
    source: {
      search: "Suche: {{query}}",
      recommended: "{{playlist}}: Empfohlen",
    },
  });
  await i18n.changeLanguage("de");
});
afterAll(async () => {
  await i18n.changeLanguage("en");
  i18n.removeResourceBundle("de", "common");
  i18n.removeResourceBundle("de", "player");
});

describe("sourceLabel", () => {
  it("translates SONE's own lists", () => {
    expect(label("favorites", "Loved Tracks", { id: "favorites" })).toBe(
      "Lieblingstitel",
    );
    expect(label("favorites", "Loved Videos", { id: "favorites-videos" })).toBe(
      "Lieblingsvideos",
    );
    expect(label("save-for-later", "Save for Later")).toBe("Für später");
    expect(label("local", "Local", { id: "local" })).toBe("Lokal");
    expect(label("local-album", "Local")).toBe("Local");
    expect(label("search", "Search: x", { id: "x" })).toBe("Suche: x");
    expect(label("playlist-recs", "Mine: Recommended")).toBe("Mine: Empfohlen");
  });

  it("translates a radio from what it is based on", () => {
    expect(
      label("radio", "Song Radio", {
        radioOf: { kind: "track", name: "Song", artistName: "Band" },
      }),
    ).toBe("Radio zu „Song“");
    expect(
      label("mix", "Band Radio", { radioOf: { kind: "artist", name: "Band" } }),
    ).toBe("Radio von Band");
    expect(label("radio", "Song Radio")).toBe("Song Radio");
  });

  it.each([
    ["playlist", "Playlist", "Playliste"],
    ["artist", "Artist", "Künstler"],
    ["artist-tracks", "Artist", "Künstler"],
    ["mix", "Mix", "Mixtape"],
    ["radio", "Track Radio", "Titelradio"],
  ])("translates the name saved for a %s without one", (type, saved, shown) => {
    expect(label(type, saved)).toBe(shown);
  });

  it("keeps real names", () => {
    expect(label("playlist", "Loved Tracks")).toBe("Loved Tracks");
    expect(label("playlist", "Mix")).toBe("Mix");
    expect(label("album", "Artist")).toBe("Artist");
    expect(label("mix", "My Mix 1")).toBe("My Mix 1");
  });
});
