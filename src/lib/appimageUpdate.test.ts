import { afterEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { openUrl } from "@tauri-apps/plugin-opener";
import { createStore } from "jotai";
import { lastUpdateCheckAtom, updateInfoAtom } from "../atoms/updates";

const unlisten = vi.hoisted(() => vi.fn());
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
    return Promise.resolve(unlisten);
  }),
}));

import {
  installUpdate,
  recordUpdateCheck,
  runAppImageUpdate,
  updateToastAction,
  type AppImageUpdateState,
} from "./appimageUpdate";

const info = (available: boolean, appimageUpdatable: boolean) => ({
  available,
  appimageUpdatable,
  current: "0.23.0",
  latest: "0.24.0",
  url: "u",
});

afterEach(() => {
  vi.mocked(invoke).mockReset();
  unlisten.mockClear();
});

describe("updateToastAction", () => {
  it("offers Update only for an available update the AppImage can install", () => {
    expect(updateToastAction(info(true, true))).toBe("update");
    expect(updateToastAction(info(true, false))).toBe("view");
    expect(updateToastAction(info(false, true))).toBe("view");
    expect(updateToastAction(info(false, false))).toBe("view");
  });
});

describe("runAppImageUpdate", () => {
  it("reports progress and ends installed", async () => {
    const states: AppImageUpdateState[] = [];
    vi.mocked(invoke).mockImplementation(async () => {
      handlers["appimage-update-progress"]({
        payload: { downloaded: 5, total: 10 },
      });
      return "0.24.0";
    });
    await runAppImageUpdate((s) => states.push(s));
    expect(listen).toHaveBeenCalledWith(
      "appimage-update-progress",
      expect.any(Function),
    );
    expect(invoke).toHaveBeenCalledWith("install_appimage_update");
    expect(states).toContainEqual({
      phase: "downloading",
      downloaded: 5,
      total: 10,
    });
    expect(states[states.length - 1]).toEqual({
      phase: "installed",
      version: "0.24.0",
    });
    expect(unlisten).toHaveBeenCalled();
  });

  it("ends in error with a string message when the backend error is not a string", async () => {
    const states: AppImageUpdateState[] = [];
    vi.mocked(invoke).mockRejectedValue({
      kind: "Api",
      message: { status: 500, body: "x" },
    });
    await expect(
      runAppImageUpdate((s) => states.push(s)),
    ).resolves.toBeUndefined();
    const last = states[states.length - 1]!;
    expect(last.phase).toBe("error");
    expect(typeof (last as { message: unknown }).message).toBe("string");
    expect(unlisten).toHaveBeenCalled();
  });

  it("passes the backend's update message through", async () => {
    const states: AppImageUpdateState[] = [];
    vi.mocked(invoke).mockRejectedValue({
      kind: "Update",
      message: "Can't update here",
    });
    await runAppImageUpdate((s) => states.push(s));
    expect(states[states.length - 1]).toEqual({
      phase: "error",
      message: "Can't update here",
    });
  });
});

describe("installUpdate", () => {
  it("offers the release page on any install failure", async () => {
    vi.mocked(invoke).mockRejectedValue({
      kind: "Update",
      message: "Can't update here: /opt isn't writable.",
    });
    const showToast = vi.fn();
    await installUpdate(createStore(), showToast, info(true, true));
    const [message, type, , action] =
      showToast.mock.calls[showToast.mock.calls.length - 1];
    expect(message).toBe("Can't update here: /opt isn't writable.");
    expect(type).toBe("error");
    expect(action.label).toBe("View release");
    action.onClick();
    expect(openUrl).toHaveBeenCalledWith("u");
  });
});

describe("recordUpdateCheck", () => {
  it("stores the answer and the time of the check", () => {
    const store = createStore();
    vi.spyOn(Date, "now").mockReturnValue(1_700_000_000_000);
    recordUpdateCheck(store, info(false, false));
    expect(store.get(updateInfoAtom)).toEqual(info(false, false));
    expect(store.get(lastUpdateCheckAtom)).toBe(1_700_000_000_000);
    vi.mocked(Date.now).mockRestore();
  });
});
