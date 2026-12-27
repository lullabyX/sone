import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { Provider, createStore } from "jotai";

const playMedia = vi.hoisted(() => vi.fn());
vi.mock("../hooks/useMediaPlay", () => ({ useMediaPlay: () => playMedia }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(async () => null) }));
vi.mock("../api/tidal", async (original) => ({
  ...(await original<typeof import("../api/tidal")>()),
  getPlaylistFolders: vi.fn(async () => ({})),
  normalizePlaylistFolders: vi.fn(() => ({
    items: [
      {
        kind: "playlist",
        data: { uuid: "p1", title: "Road trip", numberOfTracks: 3 },
      },
    ],
    cursor: null,
    totalNumberOfItems: 1,
  })),
}));

import Sidebar from "./Sidebar";
import { authTokensAtom } from "../atoms/auth";
import { ToastProvider } from "../contexts/ToastContext";

describe("Sidebar playlists", () => {
  afterEach(cleanup);

  it("opens a playlist on click and plays it on double-click", async () => {
    const store = createStore();
    store.set(authTokensAtom, { user_id: 1 } as never);
    render(
      <Provider store={store}>
        <ToastProvider>
          <Sidebar />
        </ToastProvider>
      </Provider>,
    );
    const row = await screen.findByTitle("Road trip");
    const pushes = vi.spyOn(window.history, "pushState");

    fireEvent.click(row, { detail: 1 });
    expect(playMedia).not.toHaveBeenCalled();
    fireEvent.click(row, { detail: 2 });
    fireEvent.doubleClick(row);

    expect(pushes).toHaveBeenCalledTimes(1);
    expect(playMedia).toHaveBeenCalledWith(
      expect.objectContaining({ type: "playlist", uuid: "p1" }),
    );
  });
});
