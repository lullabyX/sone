import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createStore } from "jotai";
import { invoke } from "@tauri-apps/api/core";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

import { startVideoSession } from "./videoSession";
import { castTargetAtom, localVolumeBeforeCastAtom } from "../atoms/cast";
import { volumeAtom } from "../atoms/playback";

const DEVICE = {
  id: "d1",
  name: "Living Room",
  model: null,
  host: "192.168.1.20",
  port: 8009,
};

beforeEach(() => {
  vi.mocked(invoke).mockReset();
  vi.mocked(invoke).mockImplementation(async (cmd: string) =>
    cmd === "get_video_metadata" ? { id: 3, title: "V", duration: 60 } : {},
  );
});

afterEach(() => localStorage.clear());

describe("startVideoSession", () => {
  it("starting a video while casting returns to this computer first", async () => {
    const store = createStore();
    store.set(castTargetAtom, DEVICE);
    store.set(localVolumeBeforeCastAtom, 0.3);
    store.set(volumeAtom, 0.9);

    await startVideoSession(store, { id: 3 });

    const order = vi.mocked(invoke).mock.calls.map(([c]) => c);
    expect(order.slice(0, 3)).toEqual([
      "cast_disconnect",
      "set_volume",
      "stop_track",
    ]);
    expect(order).toContain("get_video_stream_info");
    expect(order).not.toContain("play_tidal_track");
    expect(store.get(castTargetAtom)).toBeNull();
    expect(store.get(volumeAtom)).toBe(0.3);
    expect(store.get(localVolumeBeforeCastAtom)).toBeNull();
    expect(invoke).toHaveBeenCalledWith("set_volume", { level: 0.3 });
  });

  it("leaves the output alone when not casting", async () => {
    const store = createStore();

    await startVideoSession(store, { id: 3 });

    expect(invoke).not.toHaveBeenCalledWith("cast_disconnect");
    expect(invoke).not.toHaveBeenCalledWith("set_volume", expect.anything());
  });
});
