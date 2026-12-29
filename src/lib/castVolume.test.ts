import { describe, expect, it } from "vitest";
import { createStore } from "jotai";
import { castTargetAtom, castVolumeControlAtom } from "../atoms/cast";
import { castVolumeStep, stepCastLevel } from "./castVolume";

const DEVICE = {
  id: "d1",
  name: "Living Room",
  model: null,
  host: "192.168.1.20",
  port: 8009,
};

describe("castVolumeStep", () => {
  it("is none on this computer", () => {
    const store = createStore();
    store.set(castVolumeControlAtom, { step: 0.05, fixed: false });
    expect(castVolumeStep(store)).toBeNull();
  });

  it("is the device's own step while casting", () => {
    const store = createStore();
    store.set(castTargetAtom, DEVICE);
    store.set(castVolumeControlAtom, { step: 0.05, fixed: false });
    expect(castVolumeStep(store)).toBe(0.05);
  });

  it("is 2 % when the device names no step", () => {
    const store = createStore();
    store.set(castTargetAtom, DEVICE);
    expect(castVolumeStep(store)).toBe(0.02);
  });
});

describe("stepCastLevel", () => {
  it("steps without float noise and stays within 0–1", () => {
    expect(stepCastLevel(0.3, 0.1)).toBe(0.4);
    expect(stepCastLevel(0.5, 0.125)).toBe(0.625);
    expect(stepCastLevel(0.99, 0.05)).toBe(1);
    expect(stepCastLevel(0.01, -0.02)).toBe(0);
  });
});
