import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { act, cleanup, renderHook } from "@testing-library/react";
import { Provider, createStore } from "jotai";
import type { ReactNode } from "react";

const { invoke } = vi.hoisted(() => ({
  invoke: vi.fn((_command: string, _args?: unknown) =>
    Promise.resolve<unknown>(undefined),
  ),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(() => Promise.resolve(() => {})),
}));
vi.mock("./usePlaybackActions", () => ({ usePlaybackActions: () => ({}) }));
vi.mock("./usePlaySource", () => ({ usePlaySource: () => vi.fn() }));

import { useMcpBridge } from "./useMcpBridge";
import {
  currentTrackAtom,
  playbackSourceAtom,
  streamInfoAtom,
} from "../atoms/playback";
import type { StreamInfo, Track } from "../types";

let store: ReturnType<typeof createStore>;
const wrapper = ({ children }: { children: ReactNode }) => (
  <Provider store={store}>{children}</Provider>
);

const track = (id: number) =>
  ({ id, title: `Track ${id}`, duration: 200 }) as Track;
const flac = (sampleRate: number): StreamInfo => ({
  url: "https://example.com/a",
  codec: "FLAC",
  bitDepth: 24,
  sampleRate,
  audioQuality: "HI_RES_LOSSLESS",
});

/** The last state the MCP server was given. */
const published = () =>
  invoke.mock.calls.filter(([c]) => c === "mcp_publish_state").pop()![1] as {
    nowPlaying: {
      trackId: number;
      artists: string[];
      isrc: string | null;
      playingFrom: { type: string; name: string } | null;
    } | null;
    source: { sampleRate: number } | null;
  };

beforeEach(() => {
  invoke.mockClear();
  store = createStore();
  renderHook(() => useMcpBridge(), { wrapper });
});
afterEach(cleanup);

it("publishes the current track's stream format, without its address", () => {
  act(() => store.set(currentTrackAtom, track(1)));
  expect(published().source).toBeNull();
  act(() => store.set(streamInfoAtom, flac(96_000)));
  expect(published().source).toEqual({
    codec: "flac",
    sampleRate: 96_000,
    bitDepth: 24,
    audioQuality: "HI_RES_LOSSLESS",
  });
});

it("never gives a track the format of the one before it", () => {
  act(() => store.set(currentTrackAtom, track(1)));
  act(() => store.set(streamInfoAtom, flac(96_000)));
  act(() => store.set(currentTrackAtom, track(2)));
  expect(published()).toMatchObject({
    nowPlaying: { trackId: 2 },
    source: null,
  });
  act(() => store.set(streamInfoAtom, flac(44_100)));
  expect(published().source?.sampleRate).toBe(44_100);
});

it("keeps the format when a gapless track and its stream come together", () => {
  act(() => store.set(currentTrackAtom, track(1)));
  act(() => store.set(streamInfoAtom, flac(96_000)));
  act(() => {
    store.set(currentTrackAtom, track(2));
    store.set(streamInfoAtom, flac(44_100));
  });
  expect(published()).toMatchObject({
    nowPlaying: { trackId: 2 },
    source: { sampleRate: 44_100 },
  });
});

it("keeps the format when only the track's details change", () => {
  act(() => store.set(currentTrackAtom, track(1)));
  act(() => store.set(streamInfoAtom, flac(96_000)));
  act(() => store.set(currentTrackAtom, { ...track(1), title: "Renamed" }));
  expect(published().source?.sampleRate).toBe(96_000);
});

it("publishes nothing playing once playback is reset", () => {
  act(() => store.set(currentTrackAtom, track(1)));
  act(() => store.set(streamInfoAtom, flac(96_000)));
  act(() => store.set(currentTrackAtom, null));
  expect(published()).toMatchObject({ nowPlaying: null, source: null });
});

it("publishes each artist, the ISRC and what the track is played from", () => {
  act(() => {
    store.set(playbackSourceAtom, {
      type: "playlist",
      id: "p1",
      name: "Evening",
      tracks: [],
    });
    store.set(currentTrackAtom, {
      ...track(1),
      isrc: "GBAYE0601498",
      artists: [
        { id: 1, name: "Bach" },
        { id: 2, name: "Hilary Hahn" },
      ],
    });
  });
  expect(published().nowPlaying).toMatchObject({
    artists: ["Bach", "Hilary Hahn"],
    isrc: "GBAYE0601498",
    playingFrom: { type: "playlist", name: "Evening" },
  });
});

it("publishes the one artist of a track that lists no others", () => {
  act(() =>
    store.set(currentTrackAtom, {
      ...track(1),
      artist: { id: 1, name: "Bach" },
    }),
  );
  expect(published().nowPlaying).toMatchObject({
    artists: ["Bach"],
    isrc: null,
    playingFrom: null,
  });
});
