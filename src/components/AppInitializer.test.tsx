import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { Provider, createStore } from "jotai";
import { invoke } from "@tauri-apps/api/core";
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
import { maximizedPlayerAtom } from "../atoms/ui";
import { updateInfoAtom } from "../atoms/updates";
import {
  bitPerfectAtom,
  exclusiveModeAtom,
  currentTrackAtom,
  contextSourceAtom,
  isPlayingAtom,
  playbackSourceAtom,
  preMuteVolumeAtom,
  queueAtom,
  volumeAtom,
} from "../atoms/playback";
import { proxySettingsAtom } from "../atoms/proxy";
import { eqStateAtom, eqWindowAtom } from "../atoms/equalizer";
import {
  clearResumePoint,
  currentResumePoint,
  notifySeek,
} from "../lib/playbackPosition";
import { tvModeAtom, tvVolumeLockedPingAtom } from "../atoms/tv";
import { getMixItems } from "../api/tidal";
import { castTargetAtom, localVolumeBeforeCastAtom } from "../atoms/cast";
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

describe("volume after casting", () => {
  const start = async (casting: boolean) => {
    vi.mocked(invoke).mockClear();
    vi.mocked(invoke).mockImplementation((cmd: string) =>
      Promise.resolve(
        cmd === "cast_status"
          ? { device: casting ? { id: "d1" } : null, receiver: null }
          : cmd === "get_bit_perfect"
            ? false
            : undefined,
      ),
    );
    // Both levels as saved when SONE quit while casting.
    const store = createStore();
    store.set(volumeAtom, 0.9);
    store.set(localVolumeBeforeCastAtom, 0.4);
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

  it("restores the local volume on startup after quitting while casting", async () => {
    const store = await start(false);
    expect(store.get(volumeAtom)).toBe(0.4);
    expect(store.get(localVolumeBeforeCastAtom)).toBeNull();
    expect(
      JSON.parse(localStorage.getItem("sone.localVolumeBeforeCast.v1") ?? "0"),
    ).toBeNull();
    expect(invoke).toHaveBeenCalledWith("set_volume", { level: 0.4 });
  });

  it("leaves the device's level alone when the backend is still casting", async () => {
    const store = await start(true);
    expect(store.get(volumeAtom)).toBe(0.9);
    expect(store.get(localVolumeBeforeCastAtom)).toBe(0.4);
    expect(invoke).not.toHaveBeenCalledWith("set_volume", expect.anything());
  });
});

describe("output mode shortcuts while casting", () => {
  it("Ctrl+E and Ctrl+B change nothing and say why", async () => {
    const store = createStore();
    store.set(volumeAtom, 0.4);
    store.set(castTargetAtom, {
      id: "d1",
      name: "Living Room",
      model: null,
      host: "192.168.1.20",
      port: 8009,
    });
    render(
      <Provider store={store}>
        <ToastProvider>
          <AppInitializer />
        </ToastProvider>
      </Provider>,
    );
    await act(async () => {});
    vi.mocked(invoke).mockClear();
    for (const code of ["KeyE", "KeyB"]) {
      await act(async () => {
        window.dispatchEvent(
          new KeyboardEvent("keydown", {
            code,
            key: code.slice(-1).toLowerCase(),
            ctrlKey: true,
          }),
        );
      });
    }
    expect(store.get(exclusiveModeAtom)).toBe(false);
    expect(store.get(bitPerfectAtom)).toBe(false);
    expect(store.get(volumeAtom)).toBe(0.4);
    for (const cmd of ["set_exclusive_mode", "set_bit_perfect", "set_volume"])
      expect(invoke).not.toHaveBeenCalledWith(cmd, expect.anything());
    expect(
      screen.getByText("Exclusive output is not used while casting"),
    ).toBeTruthy();
    expect(
      screen.getByText("Bit-perfect is not used while casting"),
    ).toBeTruthy();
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

  it("casting, Play resumes where the listener was, not where the encoder was", async () => {
    const store = createStore();
    store.set(castTargetAtom, {
      id: "d1",
      name: "Living Room",
      model: null,
      host: "192.168.1.20",
      port: 8009,
    } as never);
    render(
      <Provider store={store}>
        <ToastProvider>
          <AppInitializer />
        </ToastProvider>
      </Provider>,
    );
    await act(async () => {});
    store.set(currentTrackAtom, track(1));
    store.set(isPlayingAtom, true);
    notifySeek(61);
    await act(async () =>
      handlers["audio-error"]({
        payload: {
          kind: "playback_error",
          message: "Stream ended early at 70.0s of 660.0s",
          cause: "ended_early",
          position: null,
        },
      }),
    );
    expect(currentResumePoint()?.trackId).toBe(1);
    expect(currentResumePoint()?.secs).toBeCloseTo(61, 0);
    expect(store.get(isPlayingAtom)).toBe(false);
  });
});

describe("media-key seeks while casting", () => {
  it("restart the stream once for a burst, at the last position", async () => {
    const store = createStore();
    store.set(currentTrackAtom, {
      id: 1,
      title: "Song",
      duration: 300,
    } as never);
    store.set(castTargetAtom, {
      id: "d1",
      name: "Living Room",
      model: null,
      host: "192.168.1.20",
      port: 8009,
    });
    render(
      <Provider store={store}>
        <ToastProvider>
          <AppInitializer />
        </ToastProvider>
      </Provider>,
    );
    await act(async () => {});
    vi.mocked(invoke).mockClear();
    await act(async () => {
      handlers["mpris:seek"]({ payload: 10 });
      handlers["mpris:seek"]({ payload: 10 });
      handlers["mpris:seek"]({ payload: 10 });
      handlers["mpris:set-position"]({ payload: 95 });
      handlers["mpris:seek"]({ payload: -5 });
    });
    expect(invoke).not.toHaveBeenCalledWith("seek_track", expect.anything());
    await act(async () => {
      await new Promise((r) => setTimeout(r, 400));
    });
    const seeks = vi
      .mocked(invoke)
      .mock.calls.filter(([cmd]) => cmd === "seek_track");
    expect(seeks).toEqual([["seek_track", { positionSecs: 90 }]]);
  });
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
