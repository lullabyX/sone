import { describe, it, expect } from "vitest";
import { pickGaplessNext, sourcesAfterAdvance } from "./gaplessPredict";
import { localSong } from "./localLibrary.fixture";
import type { PlaybackSource, Track, QueuedTrack } from "../types";

const track = (over: Partial<QueuedTrack> = {}): Track =>
  ({ id: 1, title: "T", ...over }) as unknown as Track;

describe("pickGaplessNext", () => {
  it("returns null on repeat-one (repeat === 2) even when a head exists", () => {
    expect(
      pickGaplessNext({
        repeat: 2,
        manualHead: track(),
        contextHead: null,
      }),
    ).toBeNull();
  });

  it("returns an available manual head with no _source", () => {
    const head = track({ id: 7 });
    expect(
      pickGaplessNext({
        repeat: 0,
        manualHead: head,
        contextHead: null,
      }),
    ).toBe(head);
  });

  it("returns the context head when manualHead is null", () => {
    const head = track({ id: 9 });
    expect(
      pickGaplessNext({
        repeat: 0,
        manualHead: null,
        contextHead: head,
      }),
    ).toBe(head);
  });

  it("returns null when the manual head is unavailable (streamReady === false)", () => {
    expect(
      pickGaplessNext({
        repeat: 0,
        manualHead: track({ streamReady: false }),
        contextHead: null,
      }),
    ).toBeNull();
  });

  it("returns null when the manual head is unavailable (allowStreaming === false)", () => {
    expect(
      pickGaplessNext({
        repeat: 0,
        manualHead: track({ allowStreaming: false }),
        contextHead: null,
      }),
    ).toBeNull();
  });

  it("returns a manual head queued from another source", () => {
    const head = track({
      id: 7,
      _source: { type: "ALBUM", id: "src-2", name: "Other" },
    });
    expect(
      pickGaplessNext({ repeat: 0, manualHead: head, contextHead: null }),
    ).toBe(head);
  });

  it("returns null when both heads are null", () => {
    expect(
      pickGaplessNext({
        repeat: 0,
        manualHead: null,
        contextHead: null,
      }),
    ).toBeNull();
  });

  it("never arms a content-blocked head", () => {
    const head = track({ id: 1, ai: true });
    expect(
      pickGaplessNext({
        repeat: 0,
        manualHead: null,
        contextHead: head,
        isBlocked: (t) => !!t.ai,
      }),
    ).toBeNull();
  });

  it("never joins a local and an online song", () => {
    const next = (currentTrack: Track, contextHead: Track) =>
      pickGaplessNext({
        repeat: 0,
        manualHead: null,
        contextHead,
        currentTrack,
      });
    expect(next(localSong(1), track())).toBeNull();
    expect(next(track(), localSong(1))).toBeNull();
    expect(next(track(), track({ id: 2 }))?.id).toBe(2);
  });

  it("joins two songs of one local album", () => {
    const head = localSong(2);
    expect(
      pickGaplessNext({
        repeat: 0,
        manualHead: null,
        contextHead: head,
        currentTrack: localSong(1),
      }),
    ).toBe(head);
  });
});

describe("sourcesAfterAdvance", () => {
  const source = (id: string): PlaybackSource => ({
    type: "ALBUM",
    id,
    name: id,
    tracks: [track({ id: 3 }) as QueuedTrack],
  });

  it("switches to a manual track's source and keeps the collection to return to", () => {
    const playing = source("loved");
    expect(
      sourcesAfterAdvance({
        fromManualQueue: true,
        trackSource: {
          type: "ALBUM",
          id: "other",
          name: "Other",
          image: "img",
        },
        playbackSource: playing,
        contextSource: null,
      }),
    ).toEqual({
      playbackSource: {
        type: "ALBUM",
        id: "other",
        name: "Other",
        image: "img",
        subtitle: undefined,
        mixType: undefined,
        radioOf: undefined,
        tracks: [],
      },
      contextSource: playing,
    });
  });

  it("keeps the collection already set aside across a second manual track", () => {
    const aside = source("loved");
    const result = sourcesAfterAdvance({
      fromManualQueue: true,
      trackSource: { type: "ALBUM", id: "third", name: "Third" },
      playbackSource: source("other"),
      contextSource: aside,
    });
    expect(result.contextSource).toBe(aside);
    expect(result.playbackSource?.id).toBe("third");
  });

  it("changes nothing for a manual track without a source", () => {
    const playing = source("loved");
    expect(
      sourcesAfterAdvance({
        fromManualQueue: true,
        trackSource: undefined,
        playbackSource: playing,
        contextSource: null,
      }),
    ).toEqual({ playbackSource: playing, contextSource: null });
  });

  it("returns to the collection when its next track follows a manual one", () => {
    const aside = source("loved");
    expect(
      sourcesAfterAdvance({
        fromManualQueue: false,
        trackSource: undefined,
        playbackSource: source("other"),
        contextSource: aside,
      }),
    ).toEqual({ playbackSource: aside, contextSource: null });
  });

  it("changes nothing between two tracks of the same collection", () => {
    const playing = source("loved");
    expect(
      sourcesAfterAdvance({
        fromManualQueue: false,
        trackSource: undefined,
        playbackSource: playing,
        contextSource: null,
      }),
    ).toEqual({ playbackSource: playing, contextSource: null });
  });
});
