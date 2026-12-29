import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { Provider, createStore } from "jotai";
import { invoke } from "@tauri-apps/api/core";
import { openUrl } from "@tauri-apps/plugin-opener";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/plugin-opener", () => ({
  openUrl: vi.fn(() => Promise.resolve()),
}));

import CastButton from "./CastButton";
import { ToastProvider } from "../contexts/ToastContext";
import { castReceiverAtom, castTargetAtom } from "../atoms/cast";
import { currentTrackAtom, isPlayingAtom } from "../atoms/playback";
import { currentVideoAtom } from "../atoms/video";
import { clearResumePoint } from "../lib/playbackPosition";
import type { TidalVideo, Track } from "../types";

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
  album: { id: 9, title: "Album" },
} as Track;

function renderButton(store: ReturnType<typeof createStore>) {
  return render(
    <Provider store={store}>
      <ToastProvider>
        <CastButton />
      </ToastProvider>
    </Provider>,
  );
}

const playOn = () => screen.getByRole("button", { name: "Play on" });

beforeEach(() => {
  vi.mocked(invoke).mockReset();
  vi.mocked(invoke).mockImplementation(async (cmd: string) => {
    if (cmd === "cast_discover") return [DEVICE];
    if (cmd === "cast_connect") return { device: DEVICE, receiver: "sone" };
    if (cmd === "get_playback_position") return 37;
    if (cmd === "play_tidal_track") return { url: "" };
    return undefined;
  });
  clearResumePoint();
});

afterEach(() => {
  cleanup();
  localStorage.clear();
});

describe("CastButton", () => {
  it("explains an empty list and links to help", async () => {
    vi.mocked(invoke).mockImplementation(async (cmd: string) =>
      cmd === "cast_discover" ? [] : undefined,
    );
    renderButton(createStore());

    fireEvent.click(playOn());

    expect(await screen.findByText("No devices found")).toBeTruthy();
    expect(
      screen.getByText(
        "Devices must be on the same network. A firewall can hide them.",
      ),
    ).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Help" }));
    expect(openUrl).toHaveBeenCalledWith(
      "https://github.com/lullabyX/sone#casting",
    );
  });

  it("lists This computer and discovered devices", async () => {
    renderButton(createStore());

    fireEvent.click(playOn());

    expect(await screen.findByText("Living Room")).toBeTruthy();
    expect(screen.getByText("This computer")).toBeTruthy();
    expect(invoke).toHaveBeenCalledWith("cast_discover");
  });

  it("marks casting as beta next to the heading", async () => {
    renderButton(createStore());

    fireEvent.click(playOn());

    const beta = await screen.findByText("Beta");
    expect(beta.parentElement?.textContent).toBe("Play onBeta");
  });

  it("selecting a device calls cast_connect then replays at position", async () => {
    const store = createStore();
    store.set(currentTrackAtom, TRACK);
    store.set(isPlayingAtom, true);
    renderButton(store);

    fireEvent.click(playOn());
    fireEvent.click(await screen.findByText("Living Room"));

    await waitFor(() => expect(store.get(castTargetAtom)).toEqual(DEVICE));
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith(
        "play_tidal_track",
        expect.objectContaining({ trackId: 5, startSecs: 37 }),
      ),
    );
    const order = vi.mocked(invoke).mock.calls.map(([c]) => c);
    expect(order.indexOf("cast_connect")).toBeLessThan(
      order.indexOf("play_tidal_track"),
    );
    expect(invoke).toHaveBeenCalledWith("cast_connect", { deviceId: "d1" });
    expect(store.get(castReceiverAtom)).toBe("sone");
  });

  it("highlights while casting", async () => {
    const store = createStore();
    renderButton(store);
    expect(playOn().className).not.toContain("text-th-accent");

    act(() => store.set(castTargetAtom, DEVICE));

    expect(playOn().className).toContain("text-th-accent");
  });

  it("device rows are disabled while a video is playing", async () => {
    const store = createStore();
    store.set(currentVideoAtom, {
      id: 7,
      title: "Clip",
      duration: 200,
    } as TidalVideo);
    renderButton(store);

    fireEvent.click(playOn());
    const row = (await screen.findByText("Living Room")).closest("button")!;

    expect(row.disabled).toBe(true);
    expect(row.textContent).toContain("Not available while a video is playing");
    expect(screen.getByText("This computer").closest("button")!.disabled).toBe(
      false,
    );
    fireEvent.click(row);
    expect(invoke).not.toHaveBeenCalledWith("cast_connect", expect.anything());
  });
});
