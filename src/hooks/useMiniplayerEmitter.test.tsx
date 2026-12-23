import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { act, cleanup, renderHook } from "@testing-library/react";
import { Provider, createStore } from "jotai";
import type { PropsWithChildren } from "react";

const events = vi.hoisted(() => ({
  handlers: new Map<string, (e: { payload: unknown }) => unknown>(),
  emitTo: vi.fn((..._args: unknown[]) => Promise.resolve()),
}));
vi.mock("@tauri-apps/api/event", () => ({
  emitTo: events.emitTo,
  listen: vi.fn((name: string, handler: (e: { payload: unknown }) => void) => {
    events.handlers.set(name, handler);
    return Promise.resolve(() => {});
  }),
}));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => Promise.resolve(undefined)),
}));
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({
    show: () => Promise.resolve(),
    unminimize: () => Promise.resolve(),
    setFocus: () => Promise.resolve(),
  }),
}));
vi.mock("@tauri-apps/api/webviewWindow", () => ({
  WebviewWindow: { getByLabel: vi.fn(() => Promise.resolve(null)) },
}));

import { currentViewAtom } from "../atoms/navigation";
import { currentTrackAtom, playbackSourceAtom } from "../atoms/playback";
import { miniplayerOpenAtom } from "../atoms/ui";
import { ToastProvider } from "../contexts/ToastContext";
import type { RadioOf, Track } from "../types";
import {
  useMiniplayerEmitter,
  type MiniplayerState,
} from "./useMiniplayerEmitter";

const radioOf: RadioOf = { kind: "track", name: "Song", artistName: "Band" };

beforeEach(() => events.emitTo.mockClear());
afterEach(cleanup);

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

const send = (name: string, payload: unknown = {}) =>
  act(async () => {
    await events.handlers.get(name)!({ payload });
  });

it("sends what the mini player needs to name things itself", async () => {
  start("radio");
  await send("miniplayer-ready");
  const state = events.emitTo.mock.lastCall![2] as MiniplayerState;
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
    await send("miniplayer-command", { action: "show-source" });
    expect(store.get(currentViewAtom)).toMatchObject({
      type: "mix",
      mixId: "m1",
      mixInfo: { title: "Song Radio", radioOf },
    });
  },
);
