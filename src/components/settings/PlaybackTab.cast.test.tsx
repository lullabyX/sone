import { describe, it, expect, vi, afterEach, beforeEach } from "vitest";
import { act, render, cleanup, waitFor } from "@testing-library/react";
import { Provider, createStore } from "jotai";

let supported = true;
const invokeMock = vi.fn((cmd: string) =>
  Promise.resolve(cmd === "get_gapless_supported" ? supported : undefined),
);
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (cmd: string) => invokeMock(cmd),
}));

import PlaybackTab from "./PlaybackTab";
import { exclusiveModeAtom, gaplessAtom } from "../../atoms/playback";
import { castTargetAtom } from "../../atoms/cast";

const DEVICE = {
  id: "d1",
  name: "Living Room",
  model: null,
  host: "192.168.1.20",
  port: 8009,
};

beforeEach(() => {
  localStorage.clear();
  supported = true;
  invokeMock.mockClear();
});
afterEach(() => cleanup());

const gaplessRow = (getByText: (t: string) => HTMLElement) =>
  getByText("Gapless playback").closest("[data-setting-row]")!;

describe("PlaybackTab while casting", () => {
  it("gapless enabled while casting even with exclusive on", async () => {
    const store = createStore();
    store.set(exclusiveModeAtom, true);
    store.set(gaplessAtom, true);
    store.set(castTargetAtom, DEVICE);
    const { getByText } = render(
      <Provider store={store}>
        <PlaybackTab />
      </Provider>,
    );
    await waitFor(() =>
      expect(gaplessRow(getByText).querySelector("button")!.disabled).toBe(
        false,
      ),
    );
    expect(gaplessRow(getByText).getAttribute("title")).toBeNull();
  });

  it("gapless is greyed without GStreamer support, even with exclusive on", async () => {
    supported = false;
    const store = createStore();
    store.set(exclusiveModeAtom, true);
    store.set(castTargetAtom, DEVICE);
    const { getByText } = render(
      <Provider store={store}>
        <PlaybackTab />
      </Provider>,
    );
    await act(async () => {});
    expect(gaplessRow(getByText).querySelector("button")!.disabled).toBe(true);
    expect(gaplessRow(getByText).getAttribute("title")).toBe(
      "Not available with this GStreamer installation",
    );

    // Back on this computer, exclusive mode doesn't need it.
    act(() => store.set(castTargetAtom, null));
    expect(gaplessRow(getByText).querySelector("button")!.disabled).toBe(false);
  });
});
