import { afterEach, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { Provider } from "jotai";
import { ToastProvider } from "../contexts/ToastContext";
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

afterEach(cleanup);

it("lists the album's credits below the tracks", async () => {
  api.getAlbumPage.mockResolvedValue({
    page: {
      album: { id: 9, title: "Album" },
      tracks: [mkTrack(1)],
      sections: [],
      credits: [
        {
          creditType: "Producer",
          contributors: [{ id: 3, name: "Ann" }, { name: "Ben" }],
        },
      ],
    },
  });
  render(
    <Provider store={signedIn(42)}>
      <ToastProvider>
        <AlbumView albumId={9} onBack={vi.fn()} />
      </ToastProvider>
    </Provider>,
  );
  expect((await screen.findByText("Producer")).tagName).toBe("DT");
  expect(screen.getByText("Ann, Ben")).toBeTruthy();
});
