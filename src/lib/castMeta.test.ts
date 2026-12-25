import { describe, expect, it } from "vitest";
import { trackMeta } from "./castMeta";
import type { Track } from "../types";

const base = {
  id: 7,
  title: "Song",
  duration: 200,
  artists: [
    { id: 1, name: "A" },
    { id: 2, name: "B" },
  ],
} as Track;

describe("trackMeta", () => {
  it("builds meta with 640 cover", () => {
    const meta = trackMeta({
      ...base,
      album: { id: 99, title: "Album", cover: "ab-cd-ef" },
    });
    expect(meta).toEqual({
      trackId: 7,
      title: "Song",
      artist: "A, B",
      album: "Album",
      albumId: 99,
      artUrl: "https://resources.tidal.com/images/ab/cd/ef/640x640.jpg",
    });
  });

  it("no cover gives null artUrl", () => {
    const meta = trackMeta({ ...base, album: { id: 99, title: "Album" } });
    expect(meta.artUrl).toBeNull();
  });
});
