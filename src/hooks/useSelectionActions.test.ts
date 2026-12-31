import { describe, expect, it } from "vitest";
import type { Track } from "../types";
import { trackSource } from "./useSelectionActions";

const LOCAL = 2 ** 52;
const track = (id: number, album?: Track["album"]): Track => ({
  id,
  title: "Song",
  duration: 180,
  album,
});

describe("trackSource", () => {
  it("names the album, local or not", () => {
    expect(
      trackSource(track(1, { id: 2, title: "Album", cover: "c" })),
    ).toEqual({ type: "album", id: 2, name: "Album", image: "c" });
    expect(
      trackSource(
        track(LOCAL, { id: LOCAL + 1, title: "Mine", cover: "local:ab" }),
      ),
    ).toEqual({
      type: "local-album",
      id: LOCAL + 1,
      name: "Mine",
      image: "local:ab",
    });
  });

  it("is missing without an album, also when a local song has only a cover", () => {
    expect(trackSource(track(1))).toBeUndefined();
    expect(trackSource(track(LOCAL))).toBeUndefined();
    expect(
      trackSource(track(LOCAL, { id: 0, title: "", cover: "local:ab" })),
    ).toBeUndefined();
  });
});
