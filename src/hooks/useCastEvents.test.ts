import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  act,
  cleanup,
  renderHook,
  screen,
  waitFor,
} from "@testing-library/react";
import { Provider, createStore } from "jotai";
import React from "react";
import { invoke } from "@tauri-apps/api/core";
import { openUrl } from "@tauri-apps/plugin-opener";

const handlers = vi.hoisted(
  () => ({}) as Record<string, (e: { payload: unknown }) => void>,
);
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/plugin-opener", () => ({
  openUrl: vi.fn(() => Promise.resolve()),
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn((name: string, cb: (e: { payload: unknown }) => void) => {
    handlers[name] = cb;
    return Promise.resolve(() => {});
  }),
}));

import { useCastEvents, useCastSwitch } from "./useCastEvents";
import { GAPLESS_REARM_EVENT } from "./useGaplessPrefetch";
import { usePlaybackActions } from "./usePlaybackActions";
import { ToastProvider } from "../contexts/ToastContext";
import {
  castTargetAtom,
  castVolumeControlAtom,
  localVolumeBeforeCastAtom,
} from "../atoms/cast";
import { disconnectCast } from "../lib/castSwitch";
import {
  bitPerfectAtom,
  currentTrackAtom,
  isPlayingAtom,
  volumeLockedAtom,
  userPausedAtom,
  volumeAtom,
} from "../atoms/playback";
import {
  clearResumePoint,
  currentResumePoint,
  setResumePoint,
} from "../lib/playbackPosition";
import type { Track } from "../types";

const DEVICE = {
  id: "d1",
  name: "Living Room",
  model: "Chromecast",
  host: "192.168.1.20",
  port: 8009,
};
const TRACK = {
  id: 5,
  title: "Song",
  duration: 240,
  artists: [{ id: 1, name: "Artist" }],
  album: { id: 9, title: "Album", cover: "aa-bb" },
} as Track;
const OTHER = { ...TRACK, id: 6, title: "Other" } as Track;
const SPEAKER = { ...DEVICE, id: "d2", name: "Kitchen" };

function setup(store: ReturnType<typeof createStore>) {
  const wrapper = ({ children }: { children: React.ReactNode }) =>
    React.createElement(
      Provider,
      { store },
      React.createElement(ToastProvider, null, children),
    );
  return renderHook(
    () => {
      useCastEvents();
      return { ...useCastSwitch(), ...usePlaybackActions() };
    },
    { wrapper },
  );
}

const calls = (cmd: string) =>
  vi.mocked(invoke).mock.calls.filter(([c]) => c === cmd);

beforeEach(() => {
  vi.mocked(invoke).mockReset();
  vi.mocked(invoke).mockImplementation(async (cmd: string) => {
    if (cmd === "play_tidal_track") return { url: "" };
    if (cmd === "get_playback_position") return 12;
    return undefined;
  });
  clearResumePoint();
});

afterEach(() => {
  cleanup();
  localStorage.clear();
});

describe("useCastEvents", () => {
  it("cast-volume sets volume without invoking set_volume", async () => {
    const store = createStore();
    store.set(castTargetAtom, DEVICE);
    store.set(volumeAtom, 0.8);
    setup(store);
    await act(async () => {});

    act(() => handlers["cast-volume"]({ payload: { level: 0.3 } }));

    expect(store.get(volumeAtom)).toBe(0.3);
    expect(calls("set_volume")).toHaveLength(0);
  });

  it("cast-volume carries the device's step and a fixed volume", async () => {
    const store = createStore();
    store.set(castTargetAtom, DEVICE);
    store.set(volumeAtom, 0.8);
    setup(store);
    await act(async () => {});

    act(() =>
      handlers["cast-volume"]({
        payload: { level: 0.6, step: 0.05, fixed: false },
      }),
    );
    expect(store.get(volumeAtom)).toBe(0.6);
    expect(store.get(castVolumeControlAtom)).toEqual({
      step: 0.05,
      fixed: false,
    });
    expect(store.get(volumeLockedAtom)).toBe(false);

    act(() =>
      handlers["cast-volume"]({
        payload: { level: null, step: null, fixed: true },
      }),
    );
    expect(store.get(volumeAtom)).toBe(0.6);
    expect(store.get(volumeLockedAtom)).toBe(true);

    vi.mocked(invoke).mockImplementation(async () => undefined);
    await act(async () => {
      await disconnectCast(store);
    });
    expect(store.get(castVolumeControlAtom)).toEqual({
      step: null,
      fixed: false,
    });
  });

  it("cast-restart replays at position", async () => {
    const store = createStore();
    store.set(castTargetAtom, DEVICE);
    store.set(currentTrackAtom, TRACK);
    store.set(isPlayingAtom, true);
    const rearm = vi.fn();
    window.addEventListener(GAPLESS_REARM_EVENT, rearm);
    setup(store);
    await act(async () => {});

    await act(async () => {
      handlers["cast-restart"]({ payload: { positionSecs: 42 } });
    });

    await waitFor(() => expect(rearm).toHaveBeenCalled());
    window.removeEventListener(GAPLESS_REARM_EVENT, rearm);
    expect(calls("play_tidal_track")).toEqual([
      [
        "play_tidal_track",
        expect.objectContaining({
          trackId: 5,
          startSecs: 42,
          meta: expect.objectContaining({ trackId: 5, albumId: 9 }),
        }),
      ],
    ]);
    expect(store.get(isPlayingAtom)).toBe(true);
  });

  it("cast-restart meant for another track is ignored", async () => {
    const store = createStore();
    store.set(castTargetAtom, DEVICE);
    store.set(currentTrackAtom, OTHER);
    store.set(isPlayingAtom, true);
    setup(store);
    await act(async () => {});

    await act(async () => {
      handlers["cast-restart"]({ payload: { positionSecs: 42, trackId: 5 } });
    });

    expect(calls("play_tidal_track")).toHaveLength(0);
    expect(currentResumePoint()).toBeNull();
  });

  it("cast-restart for the current track replays it", async () => {
    const store = createStore();
    store.set(castTargetAtom, DEVICE);
    store.set(currentTrackAtom, TRACK);
    store.set(isPlayingAtom, true);
    setup(store);
    await act(async () => {});

    await act(async () => {
      handlers["cast-restart"]({ payload: { positionSecs: 42, trackId: 5 } });
    });

    await waitFor(() => expect(calls("play_tidal_track")).toHaveLength(1));
    expect(calls("play_tidal_track")[0][1]).toEqual(
      expect.objectContaining({ trackId: 5, startSecs: 42 }),
    );
  });

  it("a seek while stopped by an error only moves where Play resumes", async () => {
    const store = createStore();
    store.set(castTargetAtom, DEVICE);
    store.set(currentTrackAtom, TRACK);
    store.set(isPlayingAtom, false);
    setResumePoint(5, 30);
    setup(store);
    await act(async () => {});

    await act(async () => {
      handlers["cast-restart"]({
        payload: { positionSecs: 90, trackId: null },
      });
    });

    expect(calls("play_tidal_track")).toHaveLength(0);
    expect(currentResumePoint()).toEqual({ trackId: 5, secs: 90 });
    expect(store.get(isPlayingAtom)).toBe(false);
  });

  it("the receiver closing by itself ends casting without an error", async () => {
    const store = createStore();
    store.set(castTargetAtom, DEVICE);
    store.set(currentTrackAtom, TRACK);
    store.set(userPausedAtom, true);
    setup(store);
    await act(async () => {});

    await act(async () => {
      handlers["cast-error"]({ payload: { kind: "closed" } });
    });

    expect(
      await screen.findByText("Casting to Living Room ended."),
    ).toBeTruthy();
    expect(screen.queryByText(/stopped responding/)).toBeNull();
    await waitFor(() => expect(store.get(castTargetAtom)).toBeNull());
    expect(calls("play_tidal_track")).toHaveLength(0);
  });

  it("cast-error unreachable shows the port and help, and goes on playing here", async () => {
    const store = createStore();
    store.set(castTargetAtom, DEVICE);
    store.set(currentTrackAtom, TRACK);
    store.set(isPlayingAtom, true);
    setup(store);
    await act(async () => {});

    await act(async () => {
      handlers["cast-error"]({
        payload: {
          kind: "unreachable",
          port: 5580,
          trackId: 5,
          positionSecs: 30,
        },
      });
    });

    expect(
      await screen.findByText(
        "Couldn't reach Living Room. Allow incoming connections on port 5580, or check it's on the same network.",
      ),
    ).toBeTruthy();
    await waitFor(() => expect(store.get(castTargetAtom)).toBeNull());
    expect(calls("cast_disconnect")).toHaveLength(1);
    await waitFor(() =>
      expect(calls("play_tidal_track")).toEqual([
        [
          "play_tidal_track",
          expect.objectContaining({ trackId: 5, startSecs: 30 }),
        ],
      ]),
    );
    expect(store.get(isPlayingAtom)).toBe(true);

    act(() => screen.getByRole("button", { name: "Help" }).click());
    expect(openUrl).toHaveBeenCalledWith(
      "https://github.com/lullabyX/sone#casting",
    );
  });

  it("a device error goes on playing here where the device was", async () => {
    const store = createStore();
    store.set(castTargetAtom, DEVICE);
    store.set(currentTrackAtom, TRACK);
    store.set(isPlayingAtom, true);
    setup(store);
    await act(async () => {});

    await act(async () => {
      handlers["cast-error"]({
        payload: { kind: "device_error", trackId: 5, positionSecs: 80 },
      });
    });

    expect(
      await screen.findByText("Living Room couldn't play this track."),
    ).toBeTruthy();
    await waitFor(() =>
      expect(calls("play_tidal_track")).toEqual([
        [
          "play_tidal_track",
          expect.objectContaining({ trackId: 5, startSecs: 80 }),
        ],
      ]),
    );
    expect(store.get(castTargetAtom)).toBeNull();
    expect(store.get(isPlayingAtom)).toBe(true);
  });

  it("a device error while paused stays paused where the device was", async () => {
    const store = createStore();
    store.set(castTargetAtom, DEVICE);
    store.set(currentTrackAtom, TRACK);
    store.set(userPausedAtom, true);
    setup(store);
    await act(async () => {});

    await act(async () => {
      handlers["cast-error"]({
        payload: { kind: "device_error", trackId: 5, positionSecs: 80 },
      });
    });

    await waitFor(() => expect(store.get(castTargetAtom)).toBeNull());
    expect(calls("play_tidal_track")).toHaveLength(0);
    expect(store.get(isPlayingAtom)).toBe(false);
    expect(currentResumePoint()).toEqual({ trackId: 5, secs: 80 });
  });

  it("a device that stops answering returns here paused", async () => {
    const store = createStore();
    store.set(castTargetAtom, DEVICE);
    store.set(currentTrackAtom, TRACK);
    store.set(isPlayingAtom, true);
    setup(store);
    await act(async () => {});

    await act(async () => {
      handlers["cast-error"]({
        payload: { kind: "lost", trackId: 5, positionSecs: 80 },
      });
    });

    expect(
      await screen.findByText("Living Room stopped responding."),
    ).toBeTruthy();
    await waitFor(() => expect(store.get(castTargetAtom)).toBeNull());
    expect(calls("play_tidal_track")).toHaveLength(0);
    expect(store.get(isPlayingAtom)).toBe(false);
    expect(store.get(userPausedAtom)).toBe(true);
  });

  it("pause and play on the device show here without a command back", async () => {
    const store = createStore();
    store.set(castTargetAtom, DEVICE);
    store.set(currentTrackAtom, TRACK);
    store.set(isPlayingAtom, true);
    setup(store);
    await act(async () => {});

    act(() => handlers["cast-paused"]({ payload: { paused: true } }));
    expect(store.get(isPlayingAtom)).toBe(false);
    expect(store.get(userPausedAtom)).toBe(true);

    act(() => handlers["cast-paused"]({ payload: { paused: false } }));
    expect(store.get(isPlayingAtom)).toBe(true);
    expect(store.get(userPausedAtom)).toBe(false);
    expect(calls("pause_track")).toHaveLength(0);
    expect(calls("resume_track")).toHaveLength(0);
  });

  it("returning restores the local volume", async () => {
    const store = createStore();
    store.set(castTargetAtom, DEVICE);
    store.set(localVolumeBeforeCastAtom, 0.6);
    store.set(volumeAtom, 0.2);
    store.set(userPausedAtom, true);
    const { result } = setup(store);
    await act(async () => {});

    await act(async () => {
      await result.current.castTo(null);
    });

    expect(store.get(castTargetAtom)).toBeNull();
    expect(store.get(volumeAtom)).toBe(0.6);
    expect(store.get(localVolumeBeforeCastAtom)).toBeNull();
    const order = vi.mocked(invoke).mock.calls.map(([c]) => c);
    expect(order.indexOf("cast_disconnect")).toBeLessThan(
      order.indexOf("set_volume"),
    );
    expect(calls("set_volume")).toEqual([["set_volume", { level: 0.6 }]]);
  });

  it("a paused switch keeps the position and Play resumes there", async () => {
    const store = createStore();
    store.set(currentTrackAtom, TRACK);
    store.set(userPausedAtom, true);
    vi.mocked(invoke).mockImplementation(async (cmd: string) => {
      if (cmd === "cast_connect") return { device: DEVICE, receiver: "sone" };
      if (cmd === "get_playback_position") return 61;
      if (cmd === "play_tidal_track") return { url: "" };
      return undefined;
    });
    const { result } = setup(store);
    await act(async () => {});

    await act(async () => {
      await result.current.castTo(DEVICE);
    });

    expect(store.get(castTargetAtom)).toEqual(DEVICE);
    expect(calls("play_tidal_track")).toHaveLength(0);
    expect(store.get(isPlayingAtom)).toBe(false);

    await act(async () => {
      await result.current.resumeTrack();
    });

    expect(calls("is_track_finished")).toHaveLength(0);
    expect(calls("play_tidal_track")).toEqual([
      [
        "play_tidal_track",
        expect.objectContaining({ trackId: 5, startSecs: 61 }),
      ],
    ]);
    expect(store.get(isPlayingAtom)).toBe(true);
  });

  describe("switching while playing", () => {
    type Stopped = { trackId: number | null; positionSecs: number | null };

    function connectReturns(
      stopped: Stopped | null,
      during?: (store: ReturnType<typeof createStore>) => void,
    ) {
      return (store: ReturnType<typeof createStore>) =>
        vi.mocked(invoke).mockImplementation(async (cmd: string) => {
          if (cmd === "cast_connect") {
            during?.(store);
            return { device: DEVICE, receiver: "sone", stopped };
          }
          if (cmd === "get_playback_position") return 61;
          if (cmd === "play_tidal_track") return { url: "" };
          return undefined;
        });
    }

    async function switchWhilePlaying(
      mock: (store: ReturnType<typeof createStore>) => void,
      from: typeof DEVICE | null = null,
    ) {
      const store = createStore();
      if (from) store.set(castTargetAtom, from);
      store.set(currentTrackAtom, TRACK);
      store.set(isPlayingAtom, true);
      mock(store);
      const { result } = setup(store);
      await act(async () => {});
      await act(async () => {
        await result.current.castTo(DEVICE);
      });
      return store;
    }

    it("goes on where the switch stopped playback, not where it began", async () => {
      await switchWhilePlaying(
        connectReturns({ trackId: 5, positionSecs: 64 }),
      );
      expect(calls("play_tidal_track")).toEqual([
        [
          "play_tidal_track",
          expect.objectContaining({ trackId: 5, startSecs: 64 }),
        ],
      ]);
    });

    it("plays a track that became current during the connect at its own position", async () => {
      await switchWhilePlaying(
        connectReturns({ trackId: 6, positionSecs: 3 }, (store) =>
          store.set(currentTrackAtom, OTHER),
        ),
      );
      expect(calls("play_tidal_track")).toEqual([
        [
          "play_tidal_track",
          expect.objectContaining({ trackId: 6, startSecs: 3 }),
        ],
      ]);
    });

    it("leaves a track picked as the switch ended to its own play", async () => {
      await switchWhilePlaying(
        connectReturns({ trackId: 5, positionSecs: 64 }, (store) =>
          store.set(currentTrackAtom, OTHER),
        ),
      );
      expect(calls("play_tidal_track")).toHaveLength(0);
    });

    it("does not resume a track that ended during the connect", async () => {
      await switchWhilePlaying(
        connectReturns({ trackId: 5, positionSecs: null }),
      );
      expect(calls("play_tidal_track")).toHaveLength(0);
    });

    it("from another device, goes on where that device was", async () => {
      await switchWhilePlaying(connectReturns(null), SPEAKER);
      expect(calls("play_tidal_track")).toEqual([
        [
          "play_tidal_track",
          expect.objectContaining({ trackId: 5, startSecs: 61 }),
        ],
      ]);
    });

    it("paused during the connect, stays paused at the switch position", async () => {
      const store = await switchWhilePlaying(
        connectReturns({ trackId: 5, positionSecs: 64 }, (store) =>
          store.set(isPlayingAtom, false),
        ),
      );
      expect(calls("play_tidal_track")).toHaveLength(0);
      expect(currentResumePoint()).toEqual({ trackId: 5, secs: 64 });
      expect(store.get(isPlayingAtom)).toBe(false);
    });

    it("a failed switch leaves a track playing here as playing", async () => {
      const store = createStore();
      store.set(castTargetAtom, SPEAKER);
      store.set(currentTrackAtom, TRACK);
      store.set(isPlayingAtom, true);
      vi.mocked(invoke).mockImplementation(async (cmd: string) => {
        if (cmd === "cast_connect") throw new Error("no answer");
        if (cmd === "get_playback_position") return 50;
        if (cmd === "is_audio_playing") return true;
        return undefined;
      });
      const { result } = setup(store);
      await act(async () => {});
      await act(async () => {
        await result.current.castTo(DEVICE);
      });
      expect(store.get(castTargetAtom)).toBeNull();
      expect(store.get(isPlayingAtom)).toBe(true);
      expect(currentResumePoint()).toBeNull();
    });

    it("a failed switch with nothing playing here holds the old device's position", async () => {
      const store = createStore();
      store.set(castTargetAtom, SPEAKER);
      store.set(currentTrackAtom, TRACK);
      store.set(isPlayingAtom, true);
      vi.mocked(invoke).mockImplementation(async (cmd: string) => {
        if (cmd === "cast_connect") throw new Error("no answer");
        if (cmd === "get_playback_position") return 50;
        if (cmd === "is_audio_playing") return false;
        return undefined;
      });
      const { result } = setup(store);
      await act(async () => {});
      await act(async () => {
        await result.current.castTo(DEVICE);
      });
      expect(store.get(isPlayingAtom)).toBe(false);
      expect(currentResumePoint()).toEqual({ trackId: 5, secs: 50 });
    });
  });

  it("a failed connect forgets the device's volume step and lock", async () => {
    const store = createStore();
    store.set(volumeAtom, 0.7);
    vi.mocked(invoke).mockImplementation(async (cmd: string) => {
      if (cmd === "cast_connect") {
        handlers["cast-volume"]({
          payload: { level: 0.3, step: 0.05, fixed: true },
        });
        throw new Error("no answer");
      }
      return undefined;
    });
    const { result } = setup(store);
    await act(async () => {});
    await act(async () => {
      await result.current.castTo(DEVICE);
    });
    expect(store.get(volumeAtom)).toBe(0.7);
    expect(store.get(castVolumeControlAtom)).toEqual({
      step: null,
      fixed: false,
    });
  });

  it("bit-perfect does not lock the volume while casting", async () => {
    const store = createStore();
    store.set(bitPerfectAtom, true);
    store.set(currentTrackAtom, TRACK);
    expect(store.get(volumeLockedAtom)).toBe(true);
    store.set(castTargetAtom, DEVICE);
    const { result } = setup(store);
    await act(async () => {});

    expect(store.get(volumeLockedAtom)).toBe(false);
    await act(async () => {
      await result.current.setVolume(0.4);
    });

    expect(store.get(volumeAtom)).toBe(0.4);
    expect(calls("set_volume")).toEqual([["set_volume", { level: 0.4 }]]);
  });
});
