import { describe, expect, it } from "vitest";
import { createStore } from "jotai";
import { castTargetAtom, castVolumeControlAtom } from "../atoms/cast";
import { bitPerfectAtom } from "../atoms/playback";
import { volumeLock, volumeLockReason } from "./volumeLock";

const reason = (store: ReturnType<typeof createStore>) => {
  const lock = volumeLock(store);
  return lock && volumeLockReason(lock);
};

const DEVICE = {
  id: "d1",
  name: "Living Room",
  model: null,
  host: "192.168.1.20",
  port: 8009,
};

describe("volumeLockReason", () => {
  it("is bit-perfect output on this computer", () => {
    const store = createStore();
    expect(reason(store)).toBeNull();
    store.set(bitPerfectAtom, true);
    expect(reason(store)).toBe("Volume disabled in bit-perfect mode");
  });

  it("leaves a cast device's volume free under bit-perfect", () => {
    const store = createStore();
    store.set(bitPerfectAtom, true);
    store.set(castTargetAtom, DEVICE);
    expect(reason(store)).toBeNull();
  });

  it("is a cast device's fixed volume", () => {
    const store = createStore();
    store.set(castTargetAtom, DEVICE);
    store.set(castVolumeControlAtom, { step: null, fixed: true });
    expect(reason(store)).toBe("Living Room has a fixed volume");
  });
});
