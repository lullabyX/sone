import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { Provider } from "jotai";
import { ToastProvider } from "../contexts/ToastContext";
import { getActiveScope } from "../contexts/TrackSelectionContext";
import type { Track } from "../types";
import { mkTrack, signedIn } from "./tv/tvTestUtils";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => Promise.resolve(undefined)),
}));

vi.mock("../hooks/useNavigation", () => ({
  useNavigation: () => ({
    navigateToAlbum: vi.fn(),
    navigateToArtist: vi.fn(),
    navigateToPlaylist: vi.fn(),
    navigateToMix: vi.fn(),
    navigateToViewAll: vi.fn(),
  }),
}));

const api = vi.hoisted(() => ({ getAlbumPage: vi.fn() }));
vi.mock("../api/tidal", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../api/tidal")>()),
  ...api,
}));

import AlbumView from "./AlbumView";

// Album tracks carry no entry id, so rows key by track id.
const albumTrack = (id: number, volumeNumber: number): Track =>
  mkTrack(id, { title: `Song ${id}`, itemUuid: undefined, volumeNumber });

const selected = () =>
  Array.from(document.querySelectorAll("[data-row-key]"))
    .filter((r) => r.getAttribute("data-selected") === "true")
    .map((r) => r.textContent?.match(/Song (\d+)/)?.[1]);

describe("AlbumView selection", () => {
  beforeEach(() => {
    api.getAlbumPage.mockResolvedValue({
      page: {
        album: { id: 9, title: "Two Discs" },
        tracks: [
          albumTrack(1, 1),
          albumTrack(2, 1),
          albumTrack(3, 2),
          albumTrack(4, 2),
        ],
        sections: [],
      },
    });
  });
  afterEach(cleanup);

  it("one selection spans every disc", async () => {
    render(
      <Provider store={signedIn(42)}>
        <ToastProvider>
          <AlbumView albumId={9} onBack={vi.fn()} />
        </ToastProvider>
      </Provider>,
    );
    await screen.findByText("Song 4");
    // The rows render from a promise outside act, so their effects (the
    // scope, list registration, row subscriptions, Ctrl+A) run a tick later;
    // under load the text shows up first.
    await waitFor(() => expect(getActiveScope()).toBe("album:9"));
    const row = (n: number) =>
      screen.getByText(`Song ${n}`).closest("[data-row-key]") as HTMLElement;

    fireEvent.click(row(2), { ctrlKey: true });
    fireEvent.click(row(3), { shiftKey: true });
    expect(selected()).toEqual(["2", "3"]);

    fireEvent.keyDown(document.body, { key: "a", code: "KeyA", ctrlKey: true });
    expect(selected()).toEqual(["1", "2", "3", "4"]);
  });
});
