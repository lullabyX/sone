import { beforeEach, describe, expect, it, vi } from "vitest";
import { createStore } from "jotai";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

import { invoke } from "@tauri-apps/api/core";
import { localVolumeBeforeCastAtom } from "../atoms/cast";
import { bitPerfectAtom, volumeAtom } from "../atoms/playback";
import { restoreLocalVolume } from "./castSwitch";

const invokeMock = vi.mocked(invoke);

describe("restoreLocalVolume", () => {
  beforeEach(() => {
    invokeMock.mockReset();
    invokeMock.mockResolvedValue(undefined);
  });

  it("puts the player back at the level from before the cast", async () => {
    const store = createStore();
    store.set(volumeAtom, 0.2);
    store.set(localVolumeBeforeCastAtom, 0.6);
    await restoreLocalVolume(store);
    expect(store.get(volumeAtom)).toBe(0.6);
    expect(store.get(localVolumeBeforeCastAtom)).toBeNull();
    expect(invokeMock.mock.calls).toEqual([["set_volume", { level: 0.6 }]]);
  });

  // A level sent while the device was being stopped reaches this computer's
  // player, and bit-perfect must not play turned down.
  it("puts a bit-perfect player back at full level", async () => {
    const store = createStore();
    store.set(bitPerfectAtom, true);
    store.set(volumeAtom, 0.2);
    store.set(localVolumeBeforeCastAtom, 1);
    await restoreLocalVolume(store);
    expect(store.get(volumeAtom)).toBe(1);
    expect(invokeMock.mock.calls).toEqual([["set_volume", { level: 1 }]]);
  });

  it("does nothing when no cast changed the volume", async () => {
    const store = createStore();
    store.set(volumeAtom, 0.4);
    await restoreLocalVolume(store);
    expect(store.get(volumeAtom)).toBe(0.4);
    expect(invokeMock).not.toHaveBeenCalled();
  });
});
