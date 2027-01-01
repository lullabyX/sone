import { describe, expect, it } from "vitest";
import { parseTidalUrl } from "./tidalUrl";

describe("parseTidalUrl", () => {
  it.each(["track", "album"])("ignores a link to a local %s", (type) => {
    expect(parseTidalUrl(`tidal://${type}/${2 ** 52}`)).toBeNull();
    expect(parseTidalUrl(`tidal://${type}/${2 ** 52}?play=true`)).toBeNull();
  });

  it("still opens ordinary links", () => {
    expect(parseTidalUrl("tidal://track/123")).toEqual({
      kind: "playTrack",
      trackId: 123,
    });
    expect(parseTidalUrl("tidal://album/456")).toEqual({
      kind: "navigate",
      view: { type: "album", albumId: 456 },
    });
  });
});
