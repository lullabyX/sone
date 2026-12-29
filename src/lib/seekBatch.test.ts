import { afterEach, describe, expect, it, vi } from "vitest";
import { createStore } from "jotai";
import { currentTrackAtom } from "../atoms/playback";
import type { Track } from "../types";
import {
  cancelDeviceSeek,
  createSeekBatch,
  pendingDeviceSeek,
  seekOnDevice,
} from "./seekBatch";

afterEach(() => {
  vi.useRealTimers();
});

describe("createSeekBatch", () => {
  it("runs a burst once, at the last position", () => {
    vi.useFakeTimers();
    const seek = vi.fn();
    const batch = createSeekBatch(300, seek);
    batch.seek(10);
    vi.advanceTimersByTime(200);
    batch.seek(20);
    expect(batch.pending()).toBe(20);
    batch.seek(30);
    vi.advanceTimersByTime(299);
    expect(seek).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1);
    expect(seek).toHaveBeenCalledExactlyOnceWith(30);
    expect(batch.pending()).toBeNull();
  });

  it("drops what is pending when cancelled", () => {
    vi.useFakeTimers();
    const seek = vi.fn();
    const batch = createSeekBatch(300, seek);
    batch.seek(10);
    batch.cancel();
    vi.advanceTimersByTime(1000);
    expect(seek).not.toHaveBeenCalled();
  });
});

describe("seekOnDevice", () => {
  const track = (id: number) => ({ id, title: "T", duration: 300 }) as Track;

  afterEach(() => {
    cancelDeviceSeek();
  });

  it("runs the last seek of a burst for the track it was meant for", () => {
    vi.useFakeTimers();
    const store = createStore();
    store.set(currentTrackAtom, track(5));
    const seekTo = vi.fn();
    seekOnDevice(store, 10, seekTo);
    expect(pendingDeviceSeek(store)).toBe(10);
    seekOnDevice(store, 20, seekTo);
    vi.advanceTimersByTime(300);
    expect(seekTo).toHaveBeenCalledExactlyOnceWith(20);
  });

  it("drops a seek when the track changes before it runs", () => {
    vi.useFakeTimers();
    const store = createStore();
    store.set(currentTrackAtom, track(5));
    const seekTo = vi.fn();
    seekOnDevice(store, 40, seekTo);
    store.set(currentTrackAtom, track(6));
    expect(pendingDeviceSeek(store)).toBeNull();
    vi.advanceTimersByTime(300);
    expect(seekTo).not.toHaveBeenCalled();
  });
});
