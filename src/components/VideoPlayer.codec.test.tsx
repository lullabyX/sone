import { afterEach, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { Provider, createStore } from "jotai";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => Promise.resolve(undefined)),
}));

import {
  currentVideoAtom,
  videoExpandedAtom,
  videoStreamAtom,
} from "../atoms/video";
import { ToastProvider } from "../contexts/ToastContext";
import type { TidalVideo } from "../types";
import VideoPlayer from "./VideoPlayer";

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

// jsdom plays no video at all, so every stream fails here.
it.each([
  [false, /H\.264/],
  [true, "Unable to play this video"],
])("with H.264 support %s it says %s", async (supported, message) => {
  vi.stubGlobal("MediaSource", { isTypeSupported: () => supported });
  const store = createStore();
  store.set(currentVideoAtom, { id: 9, title: "V", duration: 1 } as TidalVideo);
  store.set(videoStreamAtom, { url: "https://x/v.m3u8" } as never);
  store.set(videoExpandedAtom, true);
  render(
    <Provider store={store}>
      <ToastProvider>
        <VideoPlayer />
      </ToastProvider>
    </Provider>,
  );
  expect(await screen.findByText(message)).toBeTruthy();
});
