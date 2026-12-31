import { afterEach, expect, it, vi } from "vitest";
import { act, cleanup, renderHook } from "@testing-library/react";
import { Provider, createStore } from "jotai";
import type { PropsWithChildren } from "react";

const { handlers, main } = vi.hoisted(() => ({
  handlers: {} as Record<string, (e: { payload: unknown }) => Promise<void>>,
  main: {
    show: vi.fn(async () => {}),
    unminimize: vi.fn(async () => {}),
    setFocus: vi.fn(async () => {}),
    isVisible: vi.fn(async () => true),
  },
}));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => Promise.resolve(undefined)),
}));
vi.mock("@tauri-apps/api/event", () => ({
  emitTo: vi.fn(() => Promise.resolve()),
  listen: vi.fn((name: string, handler: (typeof handlers)[string]) => {
    handlers[name] = handler;
    return Promise.resolve(() => {});
  }),
}));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => main }));
vi.mock("@tauri-apps/api/webviewWindow", () => ({
  WebviewWindow: { getByLabel: vi.fn(async () => null) },
}));

import { emitTo } from "@tauri-apps/api/event";
import { invoke } from "@tauri-apps/api/core";
import {
  useMiniplayerEmitter,
  type MiniplayerState,
} from "./useMiniplayerEmitter";
import { ToastProvider } from "../contexts/ToastContext";
import { currentViewAtom } from "../atoms/navigation";
import { authTokensAtom } from "../atoms/auth";
import { currentTrackAtom, playbackSourceAtom } from "../atoms/playback";
import { miniplayerOpenAtom } from "../atoms/ui";
import type { RadioOf, Track } from "../types";

const LOCAL = 2 ** 52;

const radioOf: RadioOf = { kind: "track", name: "Song", artistName: "Band" };

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

const fire = (name: string, payload: unknown = {}) =>
  act(() => handlers[name]({ payload }));

function setup() {
  const store = createStore();
  store.set(miniplayerOpenAtom, true);
  store.set(currentTrackAtom, {
    id: LOCAL,
    title: "Song",
    duration: 100,
    album: { id: LOCAL + 7, title: "Mine" },
  });
  const wrapper = ({ children }: PropsWithChildren) => (
    <Provider store={store}>
      <ToastProvider>{children}</ToastProvider>
    </Provider>
  );
  renderHook(() => useMiniplayerEmitter(), { wrapper });
  const send = (action: string) => fire("miniplayer-command", { action });
  return { store, send };
}

it.each([
  { source: { type: "local", id: "local" }, view: { type: "local" } },
  {
    source: { type: "local-album", id: LOCAL + 7 },
    view: { type: "localAlbum", albumId: LOCAL + 7 },
  },
])("shows the page of a $source.type source", async ({ source, view }) => {
  const { store, send } = setup();
  store.set(playbackSourceAtom, { ...source, name: "Mine", tracks: [] });
  await send("show-source");
  expect(main.setFocus).toHaveBeenCalled();
  expect(store.get(currentViewAtom)).toMatchObject(view);
});

it("shows the local album of the current song", async () => {
  const { store, send } = setup();
  await send("show-album");
  expect(store.get(currentViewAtom)).toMatchObject({
    type: "localAlbum",
    albumId: LOCAL + 7,
  });
});

it("ignores share, toggle-favorite and show-artist for a local song", async () => {
  const writeText = vi.fn(async () => {});
  vi.stubGlobal("navigator", { clipboard: { writeText } });
  try {
    const { store, send } = setup();
    store.set(authTokensAtom, { user_id: 7 } as never);
    const view = store.get(currentViewAtom);
    const mine = store.get(currentTrackAtom)!;
    store.set(currentTrackAtom, { ...mine, artist: { id: 0, name: "Me" } });
    for (const action of ["share", "toggle-favorite", "show-artist"])
      await send(action);
    expect(writeText).not.toHaveBeenCalled();
    expect(invoke).not.toHaveBeenCalledWith(
      "add_favorite_track",
      expect.anything(),
    );
    expect(main.setFocus).not.toHaveBeenCalled();
    expect(store.get(currentViewAtom)).toBe(view);

    store.set(currentTrackAtom, {
      id: 1,
      title: "Online",
      duration: 100,
      artist: { id: 2, name: "Artist" },
    });
    for (const action of ["share", "toggle-favorite", "show-artist"])
      await send(action);
    expect(writeText).toHaveBeenCalledTimes(1);
    expect(invoke).toHaveBeenCalledWith("add_favorite_track", {
      userId: 7,
      trackId: 1,
    });
    expect(store.get(currentViewAtom)).toMatchObject({
      type: "artist",
      artistId: 2,
    });
  } finally {
    vi.unstubAllGlobals();
  }
});

it("tells the miniplayer whether the song is local", async () => {
  const { store } = setup();
  const sent = () => vi.mocked(emitTo).mock.lastCall![2];
  await fire("miniplayer-ready");
  expect(sent()).toMatchObject({ isLocal: true });
  await act(async () =>
    store.set(currentTrackAtom, { id: 1, title: "Online", duration: 100 }),
  );
  expect(sent()).toMatchObject({ isLocal: false });
});

function start(type: "radio" | "mix") {
  const store = createStore();
  store.set(miniplayerOpenAtom, true);
  store.set(currentTrackAtom, { id: 1, title: "T", duration: 1 } as Track);
  store.set(playbackSourceAtom, {
    type,
    id: "m1",
    name: "Song Radio",
    radioOf,
    tracks: [],
  });
  const wrapper = ({ children }: PropsWithChildren) => (
    <Provider store={store}>
      <ToastProvider>{children}</ToastProvider>
    </Provider>
  );
  renderHook(() => useMiniplayerEmitter(), { wrapper });
  return store;
}

it("sends what the mini player needs to name things itself", async () => {
  start("radio");
  await fire("miniplayer-ready");
  const state = vi.mocked(emitTo).mock.lastCall![2] as MiniplayerState;
  expect(state.playbackSourceLabel).toEqual({
    type: "radio",
    id: "m1",
    name: "Song Radio",
    radioOf,
  });
  expect(state.track!.artist).toBeUndefined();
});

it.each(["radio", "mix"] as const)(
  "opens a %s with what it is based on",
  async (type) => {
    const store = start(type);
    await fire("miniplayer-command", { action: "show-source" });
    expect(store.get(currentViewAtom)).toMatchObject({
      type: "mix",
      mixId: "m1",
      mixInfo: { title: "Song Radio", radioOf },
    });
  },
);
