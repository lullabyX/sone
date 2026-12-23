import { describe, it, expect, beforeEach, vi } from "vitest";
import { renderHook, act, screen, cleanup } from "@testing-library/react";
import { Provider, createStore } from "jotai";
import type { PropsWithChildren } from "react";
import { invoke } from "@tauri-apps/api/core";
import { useMediaPlay } from "./useMediaPlay";
import { ToastProvider } from "../contexts/ToastContext";
import { usePlaybackActions } from "./usePlaybackActions";
import {
  allowExplicitAtom,
  autoplayAtom,
  contextSourceAtom,
  currentTrackAtom,
  manualQueueAtom,
  playbackSourceAtom,
  queueAtom,
} from "../atoms/playback";
import { clearCache } from "../api/tidal";
import type { MediaItemType, Track } from "../types";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => Promise.resolve({})),
}));

function setup() {
  const store = createStore();
  const wrapper = ({ children }: PropsWithChildren) => (
    <Provider store={store}>
      <ToastProvider>{children}</ToastProvider>
    </Provider>
  );
  const { result } = renderHook(() => useMediaPlay(), { wrapper });
  return { store, result };
}

beforeEach(() => {
  cleanup();
  localStorage.clear();
});

describe("useMediaPlay video", () => {
  it("returns false for an explicit video when explicit is off", async () => {
    const { store, result } = setup();
    store.set(allowExplicitAtom, false);
    let res: boolean | undefined;
    await act(async () => {
      res = await result.current({
        type: "video",
        id: 5,
        title: "V",
        explicit: true,
      });
    });
    expect(res).toBe(false);
    expect(store.get(currentTrackAtom)).toBeNull();
    expect(
      screen.getByText("Explicit content is turned off in Settings"),
    ).toBeTruthy();
  });
});

describe("useMediaPlay while a card is loading", () => {
  type Pending = {
    resolve: (v: unknown) => void;
    reject: (e: unknown) => void;
  };
  const albums = new Map<number, Pending>();
  const mixes = new Map<string, Pending>();

  const track = (id: number, extra: Partial<Track> = {}) =>
    ({ id, title: `T${id}`, duration: 100, ...extra }) as unknown as Track;
  const card = (id: number): MediaItemType => ({
    type: "album",
    id,
    title: `A${id}`,
  });
  const source = (id: number, tracks: Track[]) => ({
    type: "album",
    id,
    name: `A${id}`,
    allTracks: tracks,
  });

  beforeEach(() => {
    clearCache();
    albums.clear();
    mixes.clear();
    vi.mocked(invoke).mockImplementation((cmd, args) => {
      const a = args as { albumId: number; mixId: string };
      if (cmd === "get_album_page")
        return new Promise((resolve, reject) =>
          albums.set(a.albumId, { resolve, reject }),
        );
      if (cmd === "get_mix_items")
        return new Promise((resolve, reject) =>
          mixes.set(a.mixId, { resolve, reject }),
        );
      return Promise.resolve({});
    });
  });

  function setupCards() {
    const store = createStore();
    const wrapper = ({ children }: PropsWithChildren) => (
      <Provider store={store}>
        <ToastProvider>{children}</ToastProvider>
      </Provider>
    );
    return {
      store,
      // One hook per click: a single one ignores clicks within 250 ms.
      newCard: () => renderHook(() => useMediaPlay(), { wrapper }).result,
      actions: renderHook(() => usePlaybackActions(), { wrapper }).result,
      current: () => store.get(currentTrackAtom)?.id,
    };
  }
  const settle = (fn: () => void) =>
    act(async () => {
      fn();
      await new Promise((r) => setTimeout(r, 20));
    });
  const albumArrives = (id: number, ...trackIds: number[]) =>
    settle(() =>
      albums.get(id)!.resolve({
        page: {
          album: { id, title: `A${id}` },
          tracks: trackIds.map((t) => track(t)),
        },
        isStale: false,
      }),
    );

  it("a single click plays", async () => {
    const { newCard, current } = setupCards();
    const played = newCard().current(card(1));
    await albumArrives(1, 10, 11);
    expect(await played).toBe(true);
    expect(current()).toBe(10);
    expect(invoke).toHaveBeenCalledWith("get_album_page", {
      albumId: 1,
      parallel: false,
    });
  });

  it("the newer card wins when the older album arrives last", async () => {
    const { newCard, current } = setupCards();
    const a = newCard();
    const b = newCard();
    void a.current(card(1));
    void b.current(card(2));
    await albumArrives(2, 20, 21);
    await albumArrives(1, 10, 11);
    expect(current()).toBe(20);
  });

  it("the newer card wins when the older album arrives first", async () => {
    const { store, newCard, current } = setupCards();
    const seen: (number | undefined)[] = [];
    store.sub(currentTrackAtom, () => seen.push(current()));
    const a = newCard();
    const b = newCard();
    void a.current(card(1));
    void b.current(card(2));
    await albumArrives(1, 10, 11);
    await albumArrives(2, 20, 21);
    expect(seen).not.toContain(10);
    expect(current()).toBe(20);
  });

  it("a song started meanwhile keeps playing", async () => {
    const { store, newCard, actions, current } = setupCards();
    const played = newCard().current(card(1));
    const list = [track(5), track(6)];
    await settle(
      () =>
        void actions.current.playFromSource(list[0], list, {
          source: source(2, list),
        }),
    );
    await albumArrives(1, 10, 11);
    expect(current()).toBe(5);
    expect(store.get(queueAtom).map((t) => t.id)).toEqual([6]);
    expect(await played).toBe(false);
  });

  it("a replaced card that fails stays quiet", async () => {
    const { newCard, actions } = setupCards();
    const played = newCard().current(card(1));
    const list = [track(5), track(6)];
    await settle(
      () =>
        void actions.current.playFromSource(list[0], list, {
          source: source(2, list),
        }),
    );
    await settle(() => albums.get(1)!.reject(new Error("offline")));
    expect(await played).toBe(false);
    expect(screen.queryByText("Failed to play")).toBeNull();
  });

  it.each([
    ["an album was playing", { type: "album", id: 9, name: "P", tracks: [] }],
    ["a single song was playing", null],
  ])(
    "autoplay radio doesn't cancel a clicked card (%s)",
    async (_, playing) => {
      const { store, newCard, actions, current } = setupCards();
      store.set(autoplayAtom, true);
      store.set(currentTrackAtom, track(1, { mixes: { TRACK_MIX: "m1" } }));
      store.set(playbackSourceAtom, playing);
      await settle(() => void actions.current.playNext());
      const played = newCard().current(card(1));
      await settle(() =>
        mixes.get("m1")!.resolve({ tracks: [track(90), track(91)] }),
      );
      expect(current()).toBe(90);
      expect(invoke).toHaveBeenCalledWith("get_mix_items", {
        mixId: "m1",
        parallel: false,
      });
      await albumArrives(1, 10, 11);
      expect(await played).toBe(true);
      expect(current()).toBe(10);
    },
  );

  it("autoplay after a queued song from elsewhere doesn't cancel a clicked card", async () => {
    const { store, newCard, actions, current } = setupCards();
    store.set(autoplayAtom, true);
    store.set(currentTrackAtom, track(1, { mixes: { TRACK_MIX: "m1" } }));
    store.set(playbackSourceAtom, {
      type: "album",
      id: 3,
      name: "Queued from",
      tracks: [],
    });
    store.set(contextSourceAtom, {
      type: "album",
      id: 9,
      name: "P",
      tracks: [],
    });
    const played = newCard().current(card(1));
    await settle(() => void actions.current.playNext());
    await settle(() =>
      mixes.get("m1")!.resolve({ tracks: [track(90), track(91)] }),
    );
    expect(current()).toBe(90);
    await albumArrives(1, 10, 11);
    expect(await played).toBe(true);
    expect(current()).toBe(10);
  });

  it("a queued song starting by itself doesn't cancel a clicked card", async () => {
    const { store, newCard, actions, current } = setupCards();
    store.set(playbackSourceAtom, {
      type: "album",
      id: 9,
      name: "P",
      tracks: [],
    });
    store.set(manualQueueAtom, [
      {
        ...track(70),
        _qid: "q70",
        _source: { type: "album", id: 3, name: "Queued from" },
      } as Track,
    ]);
    const played = newCard().current(card(1));
    await settle(() => void actions.current.playNext());
    expect(current()).toBe(70);
    await albumArrives(1, 10, 11);
    expect(await played).toBe(true);
    expect(current()).toBe(10);
  });

  it("clearing the queue cancels a loading card", async () => {
    const { store, newCard, actions, current } = setupCards();
    store.set(playbackSourceAtom, {
      type: "album",
      id: 9,
      name: "P",
      tracks: [],
    });
    const played = newCard().current(card(1));
    await settle(() => actions.current.clearQueue());
    await albumArrives(1, 10, 11);
    expect(await played).toBe(false);
    expect(current()).toBeUndefined();
  });
});
