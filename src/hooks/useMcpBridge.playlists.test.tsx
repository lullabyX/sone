import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { cleanup, renderHook } from "@testing-library/react";
import { Provider, createStore } from "jotai";
import type { ReactNode } from "react";

const { invoke, playSource } = vi.hoisted(() => ({
  invoke: vi.fn((_command: string) => Promise.resolve<unknown>(undefined)),
  playSource: vi.fn(),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
const handlers = vi.hoisted(
  () => ({}) as Record<string, (e: { payload: unknown }) => void>,
);
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn((name: string, cb: (e: { payload: unknown }) => void) => {
    handlers[name] = cb;
    return Promise.resolve(() => {});
  }),
}));
vi.mock("./usePlaybackActions", () => ({ usePlaybackActions: () => ({}) }));
vi.mock("./usePlaySource", () => ({ usePlaySource: () => playSource }));
vi.mock("../api/tidal", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../api/tidal")>()),
  invalidateCache: vi.fn(),
}));

import i18n from "../i18n";
import { useMcpBridge } from "./useMcpBridge";
import { allPlaylistsAtom, updatedPlaylistsAtom } from "../atoms/playlists";
import {
  playlistRevision,
  __resetPlaylistEditsForTests,
} from "../lib/playlistEdits";

let store: ReturnType<typeof createStore>;
const wrapper = ({ children }: { children: ReactNode }) => (
  <Provider store={store}>{children}</Provider>
);

beforeEach(() => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  store = createStore();
  renderHook(() => useMcpBridge(), { wrapper });
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  __resetPlaylistEditsForTests();
});

it("tracks added or removed by the MCP server mark the playlist changed", () => {
  handlers["mcp:playlist-tracks-changed"]({
    payload: { uuid: "p", delta: -1 },
  });
  expect(playlistRevision("p")).toBe(1);
  expect(playlistRevision("q")).toBe(0);
});

it("details edited by the MCP server show in the listed playlists, its rows still current", () => {
  store.set(allPlaylistsAtom, [
    { uuid: "p", title: "Old", description: "d0" },
    { uuid: "q", title: "Q" },
  ]);
  handlers["mcp:playlist-updated"]({
    payload: { uuid: "p", title: "New", description: null },
  });
  expect(store.get(allPlaylistsAtom)).toEqual([
    { uuid: "p", title: "New", description: "d0" },
    { uuid: "q", title: "Q" },
  ]);
  handlers["mcp:playlist-updated"]({
    payload: { uuid: "p", title: null, description: "" },
  });
  expect(store.get(allPlaylistsAtom)[0]).toEqual({
    uuid: "p",
    title: "New",
    description: "",
  });
  expect(playlistRevision("p")).toBe(0);
});

it("keeps the names it saves with the queue in English", async () => {
  i18n.addResourceBundle("de", "common", {
    media: { playlist: "Wiedergabeliste", artist: "Künstler", mix: "Mixtape" },
  });
  await i18n.changeLanguage("de");
  try {
    for (const [sourceType, id, meta] of [
      ["playlist", "p", { name: "Playlist" }],
      ["artist", "1", { name: "Artist" }],
      ["artist", "2", { name: "X", subtitle: "Top tracks" }],
      ["mix", "m", { name: "Mix" }],
    ] as const) {
      invoke.mockImplementation(async (command) => {
        if (command === "get_artist_detail" && id === "2") return { name: "X" };
        if (command === "get_mix_items") return { tracks: [] };
        return undefined;
      });
      playSource.mockClear();
      handlers["mcp:play-source"]({ payload: { sourceType, id } });
      await vi.waitFor(() => expect(playSource).toHaveBeenCalled());
      expect(playSource.mock.lastCall![0].meta).toMatchObject(meta);
    }
  } finally {
    invoke.mockImplementation(() => Promise.resolve(undefined));
    await i18n.changeLanguage("en");
    i18n.removeResourceBundle("de", "common");
  }
});

it("a playlist's new description leaves its name in the sidebar", () => {
  handlers["mcp:playlist-updated"]({
    payload: { uuid: "p", title: null, description: "New" },
  });
  expect(store.get(updatedPlaylistsAtom).get("p")?.title).toBeUndefined();
});
