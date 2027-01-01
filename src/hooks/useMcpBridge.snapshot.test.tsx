import { afterEach, expect, it, vi } from "vitest";
import { cleanup, renderHook } from "@testing-library/react";
import { Provider, createStore } from "jotai";
import type { PropsWithChildren } from "react";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => Promise.resolve(undefined)),
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(() => Promise.resolve(() => {})),
}));
vi.mock("./usePlaybackActions", () => ({ usePlaybackActions: () => ({}) }));
vi.mock("./usePlaySource", () => ({ usePlaySource: () => vi.fn() }));

import { invoke } from "@tauri-apps/api/core";
import { useMcpBridge } from "./useMcpBridge";
import {
  currentTrackAtom,
  manualQueueAtom,
  queueAtom,
} from "../atoms/playback";
import type { Track } from "../types";

afterEach(() => {
  cleanup();
  vi.mocked(invoke).mockClear();
});

const LOCAL = 2 ** 52;
const online: Track = {
  id: 1,
  title: "Online",
  duration: 100,
  artist: { id: 2, name: "Artist" },
  album: { id: 3, title: "Album" },
};
const local: Track = {
  id: LOCAL,
  title: "Mine",
  duration: 200,
  artist: { id: 0, name: "Me" },
  album: { id: LOCAL + 1, title: "Tape", cover: "local:ab" },
  local: { format: "FLAC", tagged: true },
};

function published(current: Track) {
  const store = createStore();
  store.set(currentTrackAtom, current);
  store.set(manualQueueAtom, [local]);
  store.set(queueAtom, [online]);
  const wrapper = ({ children }: PropsWithChildren) => (
    <Provider store={store}>{children}</Provider>
  );
  renderHook(() => useMcpBridge(), { wrapper });
  return vi
    .mocked(invoke)
    .mock.calls.filter(([cmd]) => cmd === "mcp_publish_state")
    .slice(-1)[0][1];
}

const queue = [
  { id: LOCAL, title: "Mine", artist: "Me", local: true },
  { id: 1, title: "Online", artist: "Artist" },
];

it("marks local songs, with nothing about their files", () => {
  const state = published(local);
  expect(state).toStrictEqual({
    nowPlaying: {
      trackId: LOCAL,
      title: "Mine",
      artist: "Me",
      album: "Tape",
      durationSeconds: 200,
      positionSeconds: 0,
      isPlaying: false,
      local: true,
    },
    queue,
  });
  expect(JSON.stringify(state)).not.toMatch(/file:|local:|\//);
});

it("adds nothing to an online track", () => {
  expect(published(online)).toStrictEqual({
    nowPlaying: {
      trackId: 1,
      title: "Online",
      artist: "Artist",
      album: "Album",
      durationSeconds: 100,
      positionSeconds: 0,
      isPlaying: false,
    },
    queue,
  });
});
