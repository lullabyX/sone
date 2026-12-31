import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  renderHook,
  screen,
} from "@testing-library/react";
import { Provider, createStore } from "jotai";
import { invoke } from "@tauri-apps/api/core";
import type { PropsWithChildren } from "react";
import { listen } from "@tauri-apps/api/event";

const handlers = vi.hoisted(
  () => ({}) as Record<string, (e: { payload: unknown }) => void>,
);
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => Promise.resolve(undefined)),
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn((name: string, cb: (e: { payload: unknown }) => void) => {
    handlers[name] = cb;
    return Promise.resolve(() => {});
  }),
}));
vi.mock("@tauri-apps/api/window", () => {
  const noop = () => Promise.resolve(() => {});
  const win = {
    setFullscreen: vi.fn(() => Promise.resolve()),
    isFullscreen: vi.fn(() => Promise.resolve(false)),
    onCloseRequested: vi.fn(noop),
    listen: vi.fn(noop),
    onFocusChanged: vi.fn(noop),
    onResized: vi.fn(noop),
  };
  return { getCurrentWindow: () => win };
});
vi.mock("@tauri-apps/plugin-deep-link", () => ({
  getCurrent: vi.fn(() => Promise.resolve(null)),
  onOpenUrl: vi.fn(() => Promise.resolve(() => {})),
}));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: vi.fn() }));
vi.mock("../hooks/useOverlayBridge", () => ({ useOverlayBridge: () => {} }));
vi.mock("../hooks/useMcpBridge", () => ({ useMcpBridge: () => {} }));

import { AppInitializer } from "./AppInitializer";
import { ToastProvider } from "../contexts/ToastContext";
import { authTokensAtom, isAuthenticatedAtom } from "../atoms/auth";
import { localLibraryAtom } from "../atoms/local";
import { maximizedPlayerAtom } from "../atoms/ui";
import { currentVideoAtom } from "../atoms/video";
import { updateInfoAtom } from "../atoms/updates";
import {
  autoplayAtom,
  exclusiveModeAtom,
  bitPerfectAtom,
  currentTrackAtom,
  contextSourceAtom,
  historyAtom,
  isPlayingAtom,
  manualQueueAtom,
  playbackSourceAtom,
  preMuteVolumeAtom,
  queueAtom,
  repeatAtom,
  streamInfoAtom,
  userPausedAtom,
  volumeAtom,
} from "../atoms/playback";
import { localLibrary, localSong } from "../lib/localLibrary.fixture";
import { removeLocalFromPlayback } from "../lib/localPlayback";
import { proxySettingsAtom } from "../atoms/proxy";
import { eqStateAtom, eqWindowAtom } from "../atoms/equalizer";
import {
  clearResumePoint,
  currentResumePoint,
  isPlaybackLoading,
  markPlaybackLoading,
  setResumePoint,
} from "../lib/playbackPosition";
import { tvModeAtom, tvVolumeLockedPingAtom } from "../atoms/tv";
import { getMixItems } from "../api/tidal";
import { usePlaybackActions } from "../hooks/usePlaybackActions";
import { deferred } from "./tv/tvTestUtils";
import type { Track } from "../types";
import { setFormatLocale } from "../lib/localeFormat";

type Mode = { full?: boolean; tv?: boolean };

afterEach(() => {
  cleanup();
  vi.mocked(invoke).mockImplementation(() => Promise.resolve(undefined));
  localStorage.clear();
  sessionStorage.clear();
});

it("MPRIS SetFullscreen opens the maximized player and the state is reported back", async () => {
  const store = createStore();
  render(
    <Provider store={store}>
      <ToastProvider>
        <AppInitializer />
      </ToastProvider>
    </Provider>,
  );
  await act(async () => {});
  expect(invoke).toHaveBeenCalledWith("update_mpris_fullscreen", {
    fullscreen: false,
  });
  act(() => handlers["mpris:set-fullscreen"]({ payload: true }));
  expect(store.get(maximizedPlayerAtom)).toBe(true);
  expect(invoke).toHaveBeenLastCalledWith("update_mpris_fullscreen", {
    fullscreen: true,
  });
});

it.each([
  ["the main window", {}],
  ["the fullscreen player", { full: true }],
  ["TV mode", { tv: true }],
])("switches the equalizer on Alt+E in %s", async (_, { full, tv }: Mode) => {
  vi.mocked(invoke).mockImplementation((cmd: string) =>
    Promise.resolve(cmd === "eq_toggle" ? "on" : undefined),
  );
  const store = createStore();
  store.set(maximizedPlayerAtom, !!full);
  store.set(tvModeAtom, !!tv);
  render(
    <Provider store={store}>
      <ToastProvider>
        <AppInitializer />
      </ToastProvider>
    </Provider>,
  );
  await act(async () => {});
  await act(async () => {
    fireEvent.keyDown(document.body, { code: "KeyE", altKey: true });
  });
  expect(screen.getByText("Equalizer on")).toBeTruthy();
});

it("writes the rates of a resampled track the way the language does", async () => {
  render(
    <Provider store={createStore()}>
      <ToastProvider>
        <AppInitializer />
      </ToastProvider>
    </Provider>,
  );
  await act(async () => {});
  const resample = () =>
    act(() =>
      handlers["audio-resampled"]({ payload: { from: 44100, to: 48000 } }),
    );
  resample();
  expect(screen.getByText(/44\.1kHz.*48kHz/)).toBeTruthy();
  setFormatLocale("de", []);
  resample();
  setFormatLocale("en", []);
  expect(screen.getByText(/44,1kHz.*48kHz/)).toBeTruthy();
});

it("keeps the update check's answer for TV Settings", async () => {
  const info = {
    available: true,
    current: "1.0.0",
    latest: "1.1.0",
    url: "u",
    appimageUpdatable: false,
  };
  vi.mocked(invoke).mockImplementation((cmd: string) =>
    Promise.resolve(cmd === "check_for_update" ? info : undefined),
  );
  const store = createStore();
  render(
    <Provider store={store}>
      <ToastProvider>
        <AppInitializer />
      </ToastProvider>
    </Provider>,
  );
  await act(async () => {});
  expect(store.get(updateInfoAtom)).toEqual(info);
});

it("loads the local library once signed in", async () => {
  const library = {
    folders: [],
    songs: [],
    albums: [],
    lastScan: null,
    scanning: false,
  };
  vi.mocked(invoke).mockImplementation((cmd: string) =>
    Promise.resolve(cmd === "get_local_library" ? library : undefined),
  );
  const store = createStore();
  store.set(isAuthenticatedAtom, true);
  render(
    <Provider store={store}>
      <ToastProvider>
        <AppInitializer />
      </ToastProvider>
    </Provider>,
  );
  await act(async () => {});
  expect(store.get(localLibraryAtom)).toEqual(library);
});

describe("launch update check", () => {
  beforeEach(() => vi.mocked(invoke).mockClear());
  const info = (appimageUpdatable: boolean) => ({
    available: true,
    current: "1.0.0",
    latest: "1.1.0",
    url: "u",
    appimageUpdatable,
  });
  const start = async (
    onLaunch: unknown,
    appimageUpdatable = false,
    install: () => Promise<unknown> = async () => "1.1.0",
  ) => {
    vi.mocked(invoke).mockImplementation((cmd: string) => {
      if (cmd === "get_update_check_on_launch")
        return Promise.resolve(onLaunch);
      if (cmd === "check_for_update")
        return Promise.resolve(info(appimageUpdatable));
      if (cmd === "install_appimage_update") return install();
      return Promise.resolve(undefined);
    });
    const store = createStore();
    render(
      <Provider store={store}>
        <ToastProvider>
          <AppInitializer />
        </ToastProvider>
      </Provider>,
    );
    await act(async () => {});
    return store;
  };
  const checks = () =>
    vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === "check_for_update");

  it("skips the check when it is turned off", async () => {
    await start(false);
    expect(checks()).toHaveLength(0);
    expect(screen.queryByText(/update available/i)).toBeNull();
  });

  it("checks when the setting can't be read", async () => {
    vi.mocked(invoke).mockImplementation((cmd: string) =>
      cmd === "get_update_check_on_launch"
        ? Promise.reject(new Error("x"))
        : Promise.resolve(cmd === "check_for_update" ? info(false) : undefined),
    );
    render(
      <Provider store={createStore()}>
        <ToastProvider>
          <AppInitializer />
        </ToastProvider>
      </Provider>,
    );
    await act(async () => {});
    expect(checks()).toHaveLength(1);
  });

  it("keeps View release for builds that can't update themselves", async () => {
    await start(true, false);
    expect(screen.getByText("Update available: SONE v1.1.0")).toBeTruthy();
    expect(screen.getByRole("button", { name: "View release" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Update" })).toBeNull();
  });

  it("Update installs the AppImage and Restart now restarts", async () => {
    await start(true, true);
    await act(async () => {
      screen.getByRole("button", { name: "Update" }).click();
    });
    expect(invoke).toHaveBeenCalledWith("install_appimage_update");
    expect(screen.getByText("SONE v1.1.0 is installed")).toBeTruthy();
    act(() => screen.getByRole("button", { name: "Restart now" }).click());
    expect(invoke).toHaveBeenCalledWith("restart_after_update");
  });

  it("a failed install shows the backend's message", async () => {
    await start(true, true, () =>
      Promise.reject({ kind: "Update", message: "Can't update here" }),
    );
    await act(async () => {
      screen.getByRole("button", { name: "Update" }).click();
    });
    expect(screen.getByText("Can't update here")).toBeTruthy();
  });
});

it("fetches a mix again once its outdated copy has been refreshed", async () => {
  const mix = { mixId: "m1", tracks: [] };
  vi.mocked(invoke).mockImplementation((cmd: string) =>
    Promise.resolve(cmd === "get_mix_items" ? mix : undefined),
  );
  render(
    <Provider store={createStore()}>
      <ToastProvider>
        <AppInitializer />
      </ToastProvider>
    </Provider>,
  );
  await act(async () => {});
  const mixCalls = () =>
    vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === "get_mix_items");

  await getMixItems("m1");
  await getMixItems("m1");
  expect(mixCalls()).toHaveLength(1);

  act(() => handlers["mix-page-refreshed"]({ payload: "m1" }));
  await getMixItems("m1");
  expect(mixCalls()).toHaveLength(2);
});

describe("M mutes and unmutes", () => {
  const start = async (volume: number, bitPerfect = false) => {
    const store = createStore();
    store.set(volumeAtom, volume);
    store.set(bitPerfectAtom, bitPerfect);
    render(
      <Provider store={store}>
        <ToastProvider>
          <AppInitializer />
        </ToastProvider>
      </Provider>,
    );
    await act(async () => {});
    vi.mocked(invoke).mockClear();
    return store;
  };
  const pressM = () =>
    act(async () => {
      window.dispatchEvent(
        new KeyboardEvent("keydown", { code: "KeyM", key: "m" }),
      );
    });

  it("mutes, keeping the level, and unmutes back to it", async () => {
    const store = await start(0.6);
    await pressM();
    expect(store.get(volumeAtom)).toBe(0);
    expect(store.get(preMuteVolumeAtom)).toBe(0.6);
    expect(invoke).toHaveBeenLastCalledWith("set_volume", { level: 0 });
    await pressM();
    expect(store.get(volumeAtom)).toBe(0.6);
  });

  it("unmutes to half volume when no level was kept", async () => {
    const store = await start(0);
    await pressM();
    expect(store.get(volumeAtom)).toBe(0.5);
  });

  it("changes nothing while bit-perfect locks the volume", async () => {
    const store = await start(0.6, true);
    await pressM();
    expect(store.get(volumeAtom)).toBe(0.6);
    expect(store.get(tvVolumeLockedPingAtom)).toBe(1);
    expect(invoke).not.toHaveBeenCalledWith("set_volume", expect.anything());
  });
});

describe("network error toast", () => {
  const raise = async (tv: boolean) => {
    const store = createStore();
    store.set(tvModeAtom, tv);
    render(
      <Provider store={store}>
        <ToastProvider>
          <AppInitializer />
        </ToastProvider>
      </Provider>,
    );
    await act(async () => {});
    act(() => void window.dispatchEvent(new Event("network-error")));
  };

  it("shows on the desktop", async () => {
    await raise(false);
    expect(screen.getByText(/check your internet connection/)).toBeTruthy();
  });

  it("stays away in TV mode, where each screen says so itself", async () => {
    await raise(true);
    expect(screen.queryByText(/Network error/)).toBeNull();
  });
});

describe("an audio error's message", () => {
  const LONG = "Technisch: " + "x".repeat(100);
  const fail = async (
    message: unknown,
    rest: object = { kind: "format_change_failed" },
  ) => {
    render(
      <Provider store={createStore()}>
        <ToastProvider>
          <AppInitializer />
        </ToastProvider>
      </Provider>,
    );
    await act(async () => {});
    await act(async () =>
      handlers["audio-error"]({
        payload: { ...rest, message },
      }),
    );
  };

  it("is our own text in full when it is coded", async () => {
    await fail({
      kind: "User",
      message: { code: "overlay.hostInvalid", detail: LONG },
    });
    expect(screen.getByText(`Invalid host address: ${LONG}`)).toBeTruthy();
  });

  it("says why a 24-bit track can't play on a 16-bit DAC", async () => {
    await fail(
      { kind: "User", message: { code: "audio.bitDepthUnsupported" } },
      { kind: "playback_error", cause: "other", position: 0 },
    );
    expect(
      screen.getByText(
        "This track is 24-bit, but your DAC only supports 16-bit — turn off bit-perfect mode to play it",
      ),
    ).toBeTruthy();
  });

  it("is cut short when it is technical", async () => {
    await fail({ kind: "Audio", message: LONG });
    expect(screen.getByText(LONG.slice(0, 80) + "…")).toBeTruthy();
  });

  it("falls back when there is none", async () => {
    await fail(undefined);
    expect(screen.getByText("Playback error")).toBeTruthy();
  });
});

describe("a stream that ended early", () => {
  const track = (id: number) =>
    ({
      id,
      title: `t${id}`,
      duration: 660,
      artist: { id: 1, name: "a" },
    }) as never;

  const endEarly = async (proxy: boolean) => {
    const store = createStore();
    store.set(proxySettingsAtom, {
      ...store.get(proxySettingsAtom),
      enabled: proxy,
    });
    render(
      <Provider store={store}>
        <ToastProvider>
          <AppInitializer />
        </ToastProvider>
      </Provider>,
    );
    await act(async () => {});
    store.set(currentTrackAtom, track(1));
    store.set(queueAtom, [track(2)]);
    store.set(isPlayingAtom, true);
    vi.mocked(invoke).mockClear();
    await act(async () =>
      handlers["audio-error"]({
        payload: {
          kind: "playback_error",
          message: "Stream ended early at 21.0s of 660.0s",
          cause: "ended_early",
          position: 21,
        },
      }),
    );
    return store;
  };

  afterEach(() => clearResumePoint());

  it("stops with the interrupted toast and keeps the position, without moving on", async () => {
    const store = await endEarly(false);
    expect(screen.getByText(/the stream was interrupted/)).toBeTruthy();
    expect(currentResumePoint()).toEqual({ trackId: 1, secs: 21 });
    expect(store.get(isPlayingAtom)).toBe(false);
    const commands = vi.mocked(invoke).mock.calls.map(([c]) => c);
    expect(commands).toContain("notify_track_paused");
    expect(commands).not.toContain("play_tidal_track");
  });

  it("points at the proxy when one is on", async () => {
    await endEarly(true);
    expect(screen.getByText(/check your proxy settings/)).toBeTruthy();
  });
});

describe("an error while a local song plays", () => {
  const unreadable = "Playback stopped — this file couldn't be read";
  const failed = "Multiple tracks failed to play — stopped";
  const damaged = (n: number) => `"Song ${n}" looks damaged — skipping`;

  const start = async (songs: Track[]) => {
    const store = createStore();
    store.set(proxySettingsAtom, {
      ...store.get(proxySettingsAtom),
      enabled: true,
    });
    render(
      <Provider store={store}>
        <ToastProvider>
          <AppInitializer />
        </ToastProvider>
      </Provider>,
    );
    await act(async () => {});
    act(() => {
      store.set(currentTrackAtom, songs[0]);
      store.set(queueAtom, songs.slice(1));
      store.set(isPlayingAtom, true);
    });
    vi.mocked(invoke).mockClear();
    return store;
  };
  const raise = (payload: object) =>
    act(async () => handlers["audio-error"]({ payload }));
  const endEarly = () =>
    raise({
      kind: "playback_error",
      message: "Stream ended early at 9.7s of 20.0s",
      cause: "ended_early",
      position: 9.7,
    });
  const played = () =>
    vi
      .mocked(invoke)
      .mock.calls.filter(([cmd]) => cmd === "play_tidal_track")
      .map(([, args]) => (args as { trackId: number }).trackId);
  const songs = (n: number) =>
    Array.from({ length: n }, (_, i) => localSong(i + 1));

  afterEach(() => clearResumePoint());

  it("skips a damaged song, even with repeat-one, and forgets its position", async () => {
    const store = await start(songs(2));
    store.set(repeatAtom, 2);
    setResumePoint(localSong(1).id, 5);
    await endEarly();
    expect(screen.getByText(damaged(1))).toBeTruthy();
    expect(screen.queryByText(/proxy|stream/i)).toBeNull();
    expect(currentResumePoint()).toBeNull();
    expect(played()).toEqual([localSong(2).id]);
    expect(store.get(isPlayingAtom)).toBe(true);
  });

  it("stops after a damaged last song", async () => {
    const store = await start(songs(1));
    await endEarly();
    expect(screen.getByText(damaged(1))).toBeTruthy();
    expect(currentResumePoint()).toBeNull();
    expect(played()).toEqual([]);
    expect(store.get(isPlayingAtom)).toBe(false);
  });

  it("stops at the third damaged song in a row", async () => {
    const store = await start(songs(4));
    await endEarly();
    await endEarly();
    await endEarly();
    expect(screen.getByText(failed)).toBeTruthy();
    expect(screen.queryByText(damaged(3))).toBeNull();
    expect(played()).toEqual([localSong(2).id, localSong(3).id]);
    expect(currentResumePoint()).toBeNull();
    expect(store.get(isPlayingAtom)).toBe(false);
  });

  it("gives up on a drive that was unplugged, three songs on", async () => {
    const store = await start(songs(20));
    vi.mocked(invoke).mockImplementation((cmd: string) =>
      cmd === "play_tidal_track"
        ? Promise.reject({ kind: "Api", message: { status: 404, body: "" } })
        : Promise.resolve(undefined),
    );
    await endEarly();
    expect(played()).toHaveLength(3);
    expect(screen.getByText(failed)).toBeTruthy();
    expect(store.get(isPlayingAtom)).toBe(false);
  });

  it("stops looping over a single damaged song with repeat-all", async () => {
    const now = vi.spyOn(Date, "now");
    const store = await start(songs(1));
    store.set(repeatAtom, 1);
    for (let i = 1; i <= 3; i++) {
      now.mockReturnValue(i * 10_000);
      await endEarly();
    }
    now.mockRestore();
    expect(screen.getByText(failed)).toBeTruthy();
    expect(played()).toHaveLength(2);
    expect(store.get(isPlayingAtom)).toBe(false);
  });

  it.each(["track-finished", "track-advanced"])(
    "%s starts the count again",
    async (event) => {
      await start(songs(9));
      vi.mocked(invoke).mockImplementation((cmd: string) =>
        Promise.resolve(cmd === "get_track" ? localSong(4) : undefined),
      );
      await endEarly();
      await endEarly();
      await act(async () =>
        handlers[event]({ payload: { trackId: localSong(4).id, qid: "none" } }),
      );
      await endEarly();
      await endEarly();
      expect(screen.queryByText(failed)).toBeNull();
      await endEarly();
      expect(screen.getByText(failed)).toBeTruthy();
    },
  );

  /** The play of this song gets its reply only when the test sends it. */
  const holdReply = (n: number) => {
    let reply = () => {};
    vi.mocked(invoke).mockImplementation((cmd, args) =>
      cmd === "play_tidal_track" &&
      (args as { trackId: number }).trackId === localSong(n).id
        ? new Promise<void>((resolve) => (reply = resolve))
        : Promise.resolve(undefined),
    );
    return () => act(async () => reply());
  };
  /** Longer than the skip takes to notice that the play is through. */
  const settle = () => act(() => new Promise((r) => setTimeout(r, 120)));

  it("still skips when the error beats the reply to the play", async () => {
    await start(songs(3));
    const reply = holdReply(2);
    await endEarly();
    await endEarly();
    expect(played()).toEqual([localSong(2).id]);
    await reply();
    await settle();
    expect(played()).toEqual([localSong(2).id, localSong(3).id]);
  });

  it("stays stopped when the third error beats the reply to its play", async () => {
    const store = await start(songs(4));
    await endEarly();
    const reply = holdReply(3);
    await endEarly();
    await endEarly();
    await reply();
    await settle();
    expect(screen.getByText(failed)).toBeTruthy();
    expect(played()).toEqual([localSong(2).id, localSong(3).id]);
    expect(store.get(isPlayingAtom)).toBe(false);
  });

  it("stays stopped when the error of a clicked song beats its reply", async () => {
    const store = await start(songs(1));
    // As playTrack does until the reply.
    markPlaybackLoading(true);
    await endEarly();
    act(() => {
      store.set(isPlayingAtom, true);
      markPlaybackLoading(false);
    });
    await settle();
    expect(screen.getByText(damaged(1))).toBeTruthy();
    expect(store.get(isPlayingAtom)).toBe(false);
  });

  it.each(["pause", "stop"])(
    "doesn't skip on after a %s made meanwhile",
    async (kind) => {
      const store = await start(songs(4));
      const reply = holdReply(2);
      await endEarly();
      await endEarly();
      if (kind === "stop")
        await act(async () => handlers["mpris:stop"]({ payload: null }));
      else act(() => store.set(userPausedAtom, true));
      await reply();
      await settle();
      expect(played()).toEqual([localSong(2).id]);
      expect(store.get(isPlayingAtom)).toBe(false);
      expect(screen.queryByText(damaged(2))).toBeNull();
    },
  );

  it.each([
    {
      cause: "other",
      message: {
        kind: "User",
        message: { code: "audio.fileUnreadable", detail: null },
      },
    },
    { cause: "other" },
    { cause: "network", message: "Could not connect" },
  ])("says the file couldn't be read: %o", async (error) => {
    await start(songs(2));
    await raise({ kind: "playback_error", position: 9, ...error });
    expect(screen.getByText(unreadable)).toBeTruthy();
    expect(screen.queryByText(/proxy|stream/i)).toBeNull();
    expect(currentResumePoint()).toEqual({ trackId: localSong(1).id, secs: 9 });
    expect(played()).toEqual([]);
  });

  it.each([
    [{ kind: "device_busy" }, /Audio device is busy/],
    [{ kind: "device_disconnected" }, "Playback error"],
    [
      { kind: "format_change_failed", message: "22kHz isn't supported" },
      "22kHz isn't supported",
    ],
    [
      { kind: "playback_error", cause: "other", message: "Sink went away" },
      "Sink went away",
    ],
  ])("keeps the output's own text: %o", async (payload, text) => {
    await start(songs(2));
    await raise(payload);
    expect(screen.getByText(text)).toBeTruthy();
    expect(screen.queryByText(unreadable)).toBeNull();
  });

  it.each([
    [{ cause: "network" }, /check your proxy settings/],
    [{ cause: "ended_early" }, /check your proxy settings/],
    [{ cause: "other" }, /this track couldn't be played/],
  ])("changes nothing for an online track: %o", async (error, text) => {
    await start([{ id: 1, title: "t", duration: 660 }, localSong(1)]);
    await raise({ kind: "playback_error", position: 21, ...error });
    expect(screen.getByText(text)).toBeTruthy();
    expect(currentResumePoint()).toEqual({ trackId: 1, secs: 21 });
    expect(played()).toEqual([]);
  });
});

describe("restoring the saved queue", () => {
  const slim = (n: number) => ({
    id: localSong(n).id,
    title: "",
    duration: 0,
    _qid: `q${n}`,
  });
  const online = { id: 7, title: "Online", duration: 100, _qid: "q7" };
  const snapshot = JSON.stringify({
    currentTrack: slim(1),
    queue: [slim(2), online],
    history: [slim(3)],
    manualQueue: [slim(4)],
    playbackSource: {
      type: "local",
      id: "local",
      name: "Local",
      tracks: [slim(1), slim(2)],
    },
  });
  const ids = (tracks: { id: number }[]) => tracks.map((t) => t.id);

  const start = async (
    onDisk: string | null,
    songs: () => Promise<Track[]> = async () =>
      [1, 2, 3, 4].map((n) => localSong(n)),
  ) => {
    vi.mocked(invoke).mockImplementation((cmd: string) =>
      cmd === "load_playback_queue"
        ? Promise.resolve(onDisk)
        : cmd === "get_local_tracks"
          ? songs()
          : Promise.resolve(undefined),
    );
    const store = createStore();
    render(
      <Provider store={store}>
        <ToastProvider>
          <AppInitializer />
        </ToastProvider>
      </Provider>,
    );
    await act(async () => {});
    return store;
  };

  it.each(["disk", "localStorage"])(
    "fills in local songs saved by id on %s",
    async (place) => {
      if (place === "localStorage")
        localStorage.setItem("sone.playback-state.v1", snapshot);
      const store = await start(place === "disk" ? snapshot : null);
      expect(store.get(currentTrackAtom)?.title).toBe("Song 1");
      expect(store.get(queueAtom).map((t) => t.title)).toEqual([
        "Song 2",
        "Online",
      ]);
      expect(store.get(playbackSourceAtom)?.tracks).toHaveLength(2);
    },
  );

  it("doesn't replace what was started meanwhile", async () => {
    let answer = (_songs: Track[]) => {};
    const store = await start(
      snapshot,
      () => new Promise((resolve) => (answer = resolve)),
    );
    const started = { ...online, id: 8, _qid: "q1" };
    act(() => {
      store.set(currentTrackAtom, started);
      store.set(queueAtom, [{ ...online, id: 9, _qid: "q2" }]);
    });
    await act(async () => answer([1, 2, 3, 4].map((n) => localSong(n))));
    expect(store.get(currentTrackAtom)).toBe(started);
    expect(ids(store.get(queueAtom))).toEqual([9]);
    expect(store.get(playbackSourceAtom)).toBeNull();
    // As if it had been started after the restore.
    expect(ids(store.get(historyAtom))).toEqual([localSong(3).id]);
    expect(ids(store.get(manualQueueAtom))).toEqual([localSong(4).id]);
  });
});

it("a save still pending can't bring local songs back once they are removed", async () => {
  const store = createStore();
  render(
    <Provider store={store}>
      <ToastProvider>
        <AppInitializer />
      </ToastProvider>
    </Provider>,
  );
  await act(async () => {});
  vi.useFakeTimers();
  try {
    vi.mocked(invoke).mockClear();
    const online = { id: 7, title: "Online", duration: 100 };
    act(() => store.set(queueAtom, [localSong(1), online]));
    await act(() => vi.advanceTimersByTimeAsync(1500));
    await act(() => removeLocalFromPlayback(store));
    await act(() => vi.advanceTimersByTimeAsync(5000));
    const saves = vi
      .mocked(invoke)
      .mock.calls.filter(([cmd]) => cmd === "save_playback_queue")
      .map(([, args]) => (args as { snapshotJson: string }).snapshotJson);
    expect(saves).toHaveLength(1);
    expect(JSON.parse(saves[0]).queue).toEqual([online]);
    expect(localStorage.getItem("sone.playback-state.v1")).toBe(saves[0]);
  } finally {
    vi.useRealTimers();
  }
});

it.each([
  ["", null],
  [" under an open video", { id: 9, title: "Video", duration: 60 }],
])("takes a gone song off the media controls%s", async (_, video) => {
  const store = createStore();
  render(
    <Provider store={store}>
      <ToastProvider>
        <AppInitializer />
      </ToastProvider>
    </Provider>,
  );
  await act(async () => {});
  const shown = () =>
    vi
      .mocked(invoke)
      .mock.calls.filter(([cmd]) => cmd === "update_mpris_metadata")
      .map(([, args]) => (args as { metadata: unknown }).metadata)
      .slice(-1)[0];
  act(() => store.set(currentTrackAtom, localSong(1)));
  expect(shown()).toMatchObject({ title: "Song 1" });
  act(() => store.set(currentVideoAtom, video));
  await act(() => removeLocalFromPlayback(store));
  expect(shown()).toBeNull();
});

it("keeps the title of a video that is playing from the queue", async () => {
  const store = createStore();
  render(
    <Provider store={store}>
      <ToastProvider>
        <AppInitializer />
      </ToastProvider>
    </Provider>,
  );
  await act(async () => {});
  const video = { id: 9, title: "Video", duration: 60 };
  act(() => {
    store.set(currentTrackAtom, { ...video, itemType: "video" });
    store.set(currentVideoAtom, video);
    store.set(queueAtom, [localSong(1)]);
  });
  vi.mocked(invoke).mockClear();
  await act(() => removeLocalFromPlayback(store));
  act(() => store.set(streamInfoAtom, null));
  const commands = vi.mocked(invoke).mock.calls.map(([cmd]) => cmd);
  expect(commands).not.toContain("update_mpris_metadata");
  expect(commands).not.toContain("stop_track");
});

describe("a drive that comes and goes", () => {
  const away = (n: number) => localSong(n, { streamReady: false });
  const played = () =>
    vi
      .mocked(invoke)
      .mock.calls.filter(([cmd]) => cmd === "play_tidal_track")
      .map(([, args]) => (args as { trackId: number }).trackId);

  const start = async (
    found: () => Track[],
    looked: () => Promise<Track[]> = async () => [away(1), away(2)],
  ) => {
    const saved = JSON.stringify({
      currentTrack: localSong(1),
      queue: [localSong(2)],
    });
    vi.mocked(invoke).mockImplementation((cmd: string) =>
      cmd === "load_playback_queue"
        ? Promise.resolve(saved)
        : cmd === "get_local_tracks"
          ? looked()
          : Promise.resolve(
              cmd === "get_local_library"
                ? localLibrary({ songs: found() })
                : undefined,
            ),
    );
    const store = createStore();
    store.set(isAuthenticatedAtom, true);
    render(
      <Provider store={store}>
        <ToastProvider>
          <AppInitializer />
        </ToastProvider>
      </Provider>,
    );
    await act(async () => {});
    return store;
  };

  it("plays the restored queue once the drive is back", async () => {
    let found: Track[] = [];
    const store = await start(() => found);
    expect(store.get(queueAtom)[0].streamReady).toBe(false);
    found = [localSong(1), localSong(2)];
    await act(async () => handlers["local-library-changed"]({ payload: null }));
    vi.mocked(invoke).mockClear();
    await act(async () => handlers["track-finished"]({ payload: null }));
    expect(played()).toEqual([localSong(2).id]);
    expect(store.get(currentTrackAtom)?.id).toBe(localSong(2).id);
  });

  it("catches up when the library was read during the restore", async () => {
    let answer = (_songs: Track[]) => {};
    const store = await start(
      () => [localSong(1), localSong(2)],
      () => new Promise((resolve) => (answer = resolve)),
    );
    await act(async () => answer([away(1), away(2)]));
    expect(store.get(queueAtom)[0].streamReady).toBe(true);
  });
});

describe("a song ends while a clicked one is starting", () => {
  type Actions = ReturnType<typeof usePlaybackActions>;
  const song = (id: number) =>
    ({
      id,
      title: `t${id}`,
      duration: 200,
      artist: { id: 1, name: "a" },
    }) as Track;
  const network = { kind: "Network", message: "down" };
  const gone = { kind: "Api", message: { status: 404, body: "" } };
  const other = { kind: "Audio", message: "No decoder" };

  let reply: ReturnType<typeof deferred<unknown>>;
  /** Whether the backend has nothing left to play. */
  let finished: boolean;

  /** Song 6 plays and 11 and 12 are queued; the reply to any play waits. */
  const start = async () => {
    const store = createStore();
    store.set(autoplayAtom, false);
    const wrapper = ({ children }: PropsWithChildren) => (
      <Provider store={store}>
        <ToastProvider>{children}</ToastProvider>
      </Provider>
    );
    reply = deferred<unknown>();
    finished = false;
    vi.mocked(invoke).mockImplementation((cmd: string) =>
      cmd === "play_tidal_track"
        ? reply.promise
        : Promise.resolve(cmd === "is_track_finished" ? finished : undefined),
    );
    render(<AppInitializer />, { wrapper });
    const list = renderHook(() => usePlaybackActions(), { wrapper }).result;
    await act(async () => {});
    act(() => {
      store.set(currentTrackAtom, song(6));
      store.set(queueAtom, [song(11), song(12)]);
      store.set(isPlayingAtom, true);
    });
    vi.mocked(invoke).mockClear();
    return { store, actions: list.current };
  };
  const end = () =>
    act(async () => handlers["track-finished"]({ payload: null }));
  const settle = () => act(() => new Promise((r) => setTimeout(r, 120)));
  const answer = async () => {
    await act(async () => reply.resolve({}));
    await settle();
  };
  const count = (name: string) =>
    vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === name).length;
  const played = () =>
    vi
      .mocked(invoke)
      .mock.calls.filter(([cmd]) => cmd === "play_tidal_track")
      .map(([, args]) => (args as { trackId: number }).trackId);

  afterEach(() => {
    markPlaybackLoading(false);
    clearResumePoint();
  });

  it.each<[string, number, number[], (a: Actions) => unknown]>([
    ["a song from search", 7, [], (a) => a.playSingle(song(7))],
    ["the last queued song", 12, [11], (a) => a.playFromQueue(1)],
    ["a list of one song", 7, [], (a) => a.playAllFromSource([song(7)])],
    ["a song with others queued", 7, [11, 12], (a) => a.playTrack(song(7))],
  ])("still plays %s", async (_name, id, queued, click) => {
    const { store, actions } = await start();
    act(() => void click(actions));
    await end();
    await answer();
    expect(played()).toEqual([id]);
    expect(count("stop_track")).toBe(0);
    expect(store.get(currentTrackAtom)?.id).toBe(id);
    expect(store.get(isPlayingAtom)).toBe(true);
    expect(store.get(queueAtom).map((t) => t.id)).toEqual(queued);

    // Its own end moves on as ever.
    await end();
    expect(played()).toEqual([id, ...queued.slice(0, 1)]);
  });

  it.each<[string, number, number[], (a: Actions) => unknown]>([
    ["a song from search", 7, [], (a) => a.playSingle(song(7))],
    ["the last queued song", 12, [11], (a) => a.playFromQueue(1)],
    ["a list of one song", 7, [], (a) => a.playAllFromSource([song(7)])],
    ["a song with others queued", 7, [11, 12], (a) => a.playTrack(song(7))],
  ])(
    "still plays %s when the song before it ends while its next one is taken away",
    async (_name, id, _queued, click) => {
      const { store, actions } = await start();
      store.set(exclusiveModeAtom, true);
      act(() => void click(actions));
      await end();
      await answer();
      expect(played()).toEqual([id]);
      expect(count("stop_track")).toBe(0);
      expect(store.get(currentTrackAtom)?.id).toBe(id);
    },
  );

  it("doesn't play a clicked song after a Stop that came while its next one was taken away", async () => {
    const { store, actions } = await start();
    store.set(exclusiveModeAtom, true);
    act(() => void actions.playTrack(song(7)));
    await act(async () => handlers["mpris:stop"]({ payload: null }));
    await answer();
    expect(played()).toEqual([]);
  });

  it("still plays it after the bar was dragged meanwhile", async () => {
    const { store, actions } = await start();
    act(() => void actions.playTrack(song(7)));
    await act(() => actions.seekTo(190));
    await end();
    await answer();
    expect(played()).toEqual([7]);
    expect(store.get(currentTrackAtom)?.id).toBe(7);
  });

  it("moves on when nothing is starting", async () => {
    const { store } = await start();
    reply.resolve({});
    await end();
    expect(played()).toEqual([11]);
    expect(store.get(currentTrackAtom)?.id).toBe(11);
  });

  it("moves on when nothing is starting, even if the bar still waits", async () => {
    await start();
    markPlaybackLoading(true);
    reply.resolve({});
    await end();
    expect(played()).toEqual([11]);
  });

  it("moves on after a song so short that its end beats the reply", async () => {
    const { actions } = await start();
    act(() => void actions.playTrack(song(7)));
    await end();
    finished = true;
    await answer();
    expect(played()).toEqual([7, 11]);
  });

  it("a stop meanwhile stays a stop", async () => {
    const { store, actions } = await start();
    act(() => void actions.playTrack(song(7)));
    await end();
    await act(async () => handlers["mpris:stop"]({ payload: null }));
    finished = true;
    await act(async () => reply.reject({ kind: "Superseded" }));
    await settle();
    expect(played()).toEqual([7]);
    expect(store.get(isPlayingAtom)).toBe(false);
  });

  it.each([
    ["without network", network, /check your internet connection/],
    ["gone", gone, "Track unavailable"],
    ["refused otherwise", other, "No decoder"],
  ])(
    "a clicked song that fails says so and stops: %s",
    async (_name, error, toast) => {
      const now = vi.spyOn(Date, "now").mockReturnValue(Date.now() + 1e9);
      vi.spyOn(console, "error").mockImplementation(() => {});
      const { store, actions } = await start();
      act(() => void actions.playTrack(song(7)));
      await end();
      finished = true;
      await act(async () => reply.reject(error));
      await settle();
      now.mockRestore();
      vi.mocked(console.error).mockRestore();

      expect(screen.getByText(toast)).toBeTruthy();
      expect(played()).toEqual([7]);
      expect(store.get(currentTrackAtom)?.id).toBe(6);
      expect(store.get(isPlayingAtom)).toBe(false);
      expect(isPlaybackLoading()).toBe(false);

      reply = deferred<unknown>();
      reply.resolve({});
      await act(() => actions.playNext({ explicit: true }));
      expect(played()).toEqual([7, 11]);
      expect(store.get(currentTrackAtom)?.id).toBe(11);
      expect(store.get(isPlayingAtom)).toBe(true);
    },
  );
});

it("the like shortcut skips a local song", async () => {
  const store = createStore();
  store.set(authTokensAtom, { user_id: 7 } as never);
  render(
    <Provider store={store}>
      <ToastProvider>
        <AppInitializer />
      </ToastProvider>
    </Provider>,
  );
  await act(async () => {});
  const like = async (id: number) => {
    act(() =>
      store.set(currentTrackAtom, { id, title: "Song", duration: 100 }),
    );
    vi.mocked(invoke).mockClear();
    await act(async () => {
      window.dispatchEvent(
        new KeyboardEvent("keydown", { key: "l", code: "KeyL" }),
      );
    });
    return vi
      .mocked(invoke)
      .mock.calls.filter(([cmd]) => cmd === "add_favorite_track").length;
  };
  expect(await like(2 ** 52)).toBe(0);
  expect(screen.queryByText(/Loved/)).toBeNull();
  expect(await like(1)).toBe(1);
});

it("calls a widened format lossless only for online songs", async () => {
  const store = createStore();
  render(
    <Provider store={store}>
      <ToastProvider>
        <AppInitializer />
      </ToastProvider>
    </Provider>,
  );
  await act(async () => {});
  const widen = (track: Track) =>
    act(() => {
      store.set(currentTrackAtom, track);
      handlers["audio-bit-depth-changed"]({
        payload: { from: "F32LE", to: "S32LE" },
      });
    });
  widen(localSong(1));
  screen.getByText("DAC doesn't support F32LE — playing as S32LE");
  widen({ ...localSong(1), id: 1 });
  screen.getByText("DAC doesn't support F32LE — playing as S32LE (lossless)");
});

it("keeps what a radio is based on when the queue is saved and restored", async () => {
  const radio = {
    type: "radio",
    id: "mix-1",
    name: "Song Radio",
    radioOf: { kind: "track" as const, name: "Song", artistName: "Band" },
    tracks: [],
  };
  const start = async () => {
    const store = createStore();
    render(
      <Provider store={store}>
        <ToastProvider>
          <AppInitializer />
        </ToastProvider>
      </Provider>,
    );
    await act(async () => {});
    return store;
  };

  const before = await start();
  await act(async () => {
    before.set(playbackSourceAtom, radio);
    before.set(contextSourceAtom, radio);
  });
  const saved = localStorage.getItem("sone.playback-state.v1");
  cleanup();
  localStorage.clear();

  // The backend hands the same text back on the next start.
  vi.mocked(invoke).mockImplementation((cmd: string) =>
    Promise.resolve(cmd === "load_playback_queue" ? saved : undefined),
  );
  const after = await start();
  expect(after.get(playbackSourceAtom)).toEqual(radio);
  expect(after.get(contextSourceAtom)).toEqual(radio);
});

describe("equalizer state", () => {
  const start = async (answer: () => Promise<unknown>) => {
    const asked = vi.fn();
    vi.mocked(invoke).mockImplementation((cmd: string, args?: unknown) => {
      if (cmd !== "eq_get_state") return Promise.resolve(undefined);
      asked(args, "eq-changed" in handlers);
      return answer();
    });
    delete handlers["eq-changed"];
    const store = createStore();
    const { unmount } = render(
      <Provider store={store}>
        <ToastProvider>
          <AppInitializer />
        </ToastProvider>
      </Provider>,
    );
    await act(async () => {});
    const receives = (state: object) =>
      act(() => handlers["eq-changed"]({ payload: state }));
    return { store, asked, receives, unmount };
  };

  it("is asked for once it listens, without following the output", async () => {
    const first = { rev: 4 };
    const { store, asked } = await start(() => Promise.resolve(first));
    expect(asked.mock.calls).toEqual([[{ watch: false }, true]]);
    expect(store.get(eqStateAtom)).toBe(first);
  });

  it("is the newest one, whatever order they come in", async () => {
    let answer = (_: unknown) => {};
    const { store, receives } = await start(
      () => new Promise((resolve) => (answer = resolve)),
    );
    receives({ rev: 6 });
    await act(async () => answer({ rev: 5 }));
    expect(store.get(eqStateAtom)?.rev).toBe(6);
    receives({ rev: 8 });
    receives({ rev: 7 });
    expect(store.get(eqStateAtom)?.rev).toBe(8);
  });

  describe("that couldn't be saved", () => {
    const SAYS =
      "The equalizer's settings couldn't be saved. SONE will try again.";
    const said = () => screen.queryAllByText(SAYS).length;
    const later = (ms: number) => act(() => vi.advanceTimersByTime(ms));
    beforeEach(() => void vi.useFakeTimers());
    afterEach(() => void vi.useRealTimers());

    it("is told once, and again only if it was saved in between", async () => {
      const { receives } = await start(() => Promise.resolve({ rev: 1 }));
      expect(said()).toBe(0);
      receives({ rev: 2, saveFailed: true });
      expect(said()).toBe(1);
      later(10_000);
      receives({ rev: 3, saveFailed: true });
      expect(said()).toBe(0);
      receives({ rev: 4, saveFailed: false });
      expect(said()).toBe(0);
      receives({ rev: 5, saveFailed: true });
      expect(said()).toBe(1);
    });

    it("is told if it happened before the window was there", async () => {
      await start(() => Promise.resolve({ rev: 1, saveFailed: true }));
      expect(said()).toBe(1);
    });

    it("is told in TV mode", async () => {
      const { store, receives } = await start(() =>
        Promise.resolve({ rev: 1 }),
      );
      act(() => store.set(tvModeAtom, true));
      receives({ rev: 2, saveFailed: true });
      expect(said()).toBe(1);
    });
  });

  describe("from a file with a problem", () => {
    const said = () =>
      [...document.querySelectorAll(".sone-toasts span")].map(
        (e) => e.textContent,
      );
    const LAST = "Changes made now last only until SONE closes.";
    const NEWER = `Your presets were saved by a newer version of SONE. They are kept, but this version can't read them. ${LAST}`;
    const newer = { rev: 1, fileProblem: { kind: "newer" } };

    it.each([
      [{ kind: "newer" }, NEWER],
      [
        { kind: "unreadable" },
        `SONE can't read the file with your presets. The file is kept. ${LAST}`,
      ],
      [
        { kind: "setAside", name: "equalizer.json.broken-1766500000" },
        "The file with your presets was damaged. SONE started fresh and kept the old file: equalizer.json.broken-1766500000",
      ],
    ])("is told when a window opens: $kind", async (fileProblem, text) => {
      const { store } = await start(() =>
        Promise.resolve({ rev: 1, fileProblem }),
      );
      expect(said()).toEqual([]);
      act(() => store.set(eqWindowAtom, "panel"));
      expect(said()).toEqual([text]);
    });

    it("is told when something is changed without one", async () => {
      const { receives } = await start(() => Promise.resolve(newer));
      receives({ ...newer, rev: 2 });
      expect(said()).toEqual([]);
      receives({ ...newer, rev: 3, changedDespiteProblem: true });
      expect(said()).toEqual([NEWER]);
    });

    it("is told only once", async () => {
      vi.useFakeTimers();
      const { store, receives } = await start(() => Promise.resolve(newer));
      act(() => store.set(eqWindowAtom, "panel"));
      act(() => vi.advanceTimersByTime(20_000));
      expect(said()).toEqual([]);
      act(() => store.set(eqWindowAtom, "closed"));
      act(() => store.set(eqWindowAtom, "editor"));
      receives({
        rev: 2,
        fileProblem: { kind: "newer" },
        changedDespiteProblem: true,
      });
      expect(said()).toEqual([]);
      vi.useRealTimers();
    });
  });

  it("stops listening when it goes", async () => {
    const stop = vi.fn();
    vi.mocked(listen).mockImplementation((name, cb) => {
      handlers[name] = cb as (e: { payload: unknown }) => void;
      return Promise.resolve(name === "eq-changed" ? stop : () => {});
    });
    const { unmount } = await start(() => Promise.resolve({ rev: 1 }));
    unmount();
    await act(async () => {});
    expect(stop).toHaveBeenCalledTimes(1);
  });
});
