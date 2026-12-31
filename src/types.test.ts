import { describe, it, expect } from "vitest";
import { getTidalImageUrl, getTidalVideoUrl, type AppView } from "./types";

describe("getTidalImageUrl", () => {
  it("keeps a local cover local, in one of its two sizes", () => {
    const cover = "local:0123456789abcdef";
    expect(getTidalImageUrl(cover, 160)).toBe(`${cover}/320`);
    expect(getTidalImageUrl(cover)).toBe(`${cover}/320`);
    expect(getTidalImageUrl(cover, 640)).toBe(`${cover}/1280`);
    expect(getTidalImageUrl(cover, 1280)).toBe(`${cover}/1280`);
  });

  it("builds an online address for any other cover", () => {
    expect(getTidalImageUrl("11-22-33", 640)).toBe(
      "https://resources.tidal.com/images/11/22/33/640x640.jpg",
    );
  });
});

describe("getTidalVideoUrl", () => {
  it("returns empty string for undefined input", () => {
    expect(getTidalVideoUrl(undefined)).toBe("");
  });

  it("passes through values that are already full URLs", () => {
    const url = "https://example.com/clip.mp4";
    expect(getTidalVideoUrl(url)).toBe(url);
  });

  it("builds a /videos/ mp4 URL, converting UUID dashes to slashes", () => {
    expect(getTidalVideoUrl("11-22-33", 640)).toBe(
      "https://resources.tidal.com/videos/11/22/33/640x640.mp4",
    );
  });

  it("snaps sizes <= 640 down to the 640 bracket", () => {
    expect(getTidalVideoUrl("ab", 320)).toBe(
      "https://resources.tidal.com/videos/ab/640x640.mp4",
    );
  });

  it("keeps size exactly 640 in the 640 bracket", () => {
    expect(getTidalVideoUrl("ab", 640)).toBe(
      "https://resources.tidal.com/videos/ab/640x640.mp4",
    );
  });

  it("snaps sizes > 640 up to the 1280 bracket", () => {
    expect(getTidalVideoUrl("ab", 1280)).toBe(
      "https://resources.tidal.com/videos/ab/1280x1280.mp4",
    );
  });

  it("returns the native origin URL when size is 'origin'", () => {
    expect(getTidalVideoUrl("11-22-33", "origin")).toBe(
      "https://resources.tidal.com/videos/11/22/33/origin.mp4",
    );
  });
});

describe("AppView nav stamping", () => {
  it("carries __navId and __navSession while preserving discriminated narrowing", () => {
    const view: AppView = {
      type: "album",
      albumId: 42,
      __navId: 7,
      __navSession: "abc",
    };
    expect(view.__navId).toBe(7);
    expect(view.__navSession).toBe("abc");
    if (view.type === "album") {
      expect(view.albumId).toBe(42);
    } else {
      throw new Error("narrowing broke");
    }
  });
});
