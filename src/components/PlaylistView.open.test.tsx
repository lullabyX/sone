import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import { Provider } from "jotai";
import type { ComponentProps } from "react";
import { ToastProvider } from "../contexts/ToastContext";
import { userPlaylistsAtom } from "../atoms/playlists";
import type { Playlist } from "../types";
import { mkTrack, range, signedIn } from "./tv/tvTestUtils";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => Promise.resolve(undefined)),
}));

vi.mock("../hooks/useNavigation", () => ({
  useNavigation: () => ({
    navigateToAlbum: vi.fn(),
    navigateToArtist: vi.fn(),
  }),
}));

const api = vi.hoisted(() => ({
  getPlaylistDetails: vi.fn(),
  getPlaylistTracksPage: vi.fn(),
  getPlaylistRecommendations: vi.fn(),
}));

vi.mock("../api/tidal", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../api/tidal")>()),
  ...api,
}));

let listProps: { onLoadMore?: () => void } = {};
vi.mock("./TrackList", () => ({
  default: (props: { sortable?: boolean; onLoadMore?: () => void }) => {
    if (props.sortable) listProps = props;
    return null;
  },
}));

import PlaylistView from "./PlaylistView";

function deferred<T>() {
  let resolve!: (v: T) => void;
  const promise = new Promise<T>((r) => (resolve = r));
  return { promise, resolve };
}

const page = (from: number, count: number, total: number) => ({
  items: range(count).map((i) => mkTrack(from + i + 1)),
  totalNumberOfItems: total,
});

const settle = () => act(async () => {});

function open(
  playlistInfo?: ComponentProps<typeof PlaylistView>["playlistInfo"],
  store = signedIn(42),
) {
  render(
    <Provider store={store}>
      <ToastProvider>
        <PlaylistView
          playlistId="p"
          playlistInfo={playlistInfo}
          onBack={vi.fn()}
        />
      </ToastProvider>
    </Provider>,
  );
}

describe("Opening a playlist", () => {
  beforeEach(() => {
    for (const m of Object.values(api)) m.mockReset();
    listProps = {};
    api.getPlaylistDetails.mockResolvedValue({
      uuid: "p",
      title: "From the server",
      duration: 3720,
      accessType: "PUBLIC",
      numberOfTracks: 1,
      creator: { id: 42 },
    });
    api.getPlaylistTracksPage.mockResolvedValue(page(0, 1, 1));
    api.getPlaylistRecommendations.mockResolvedValue({
      items: range(3).map((i) => mkTrack(i + 500)),
    });
  });

  afterEach(() => {
    cleanup();
    localStorage.clear();
  });

  it("asks for the details once when it knows nothing about the playlist", async () => {
    open();
    await screen.findByText("From the server");
    expect(screen.getByText("(1:02:00)")).toBeTruthy();
    expect(screen.getByRole("button", { name: /make.*private/i })).toBeTruthy();
    await settle();
    expect(api.getPlaylistDetails).toHaveBeenCalledTimes(1);
  });

  it("asks for them once for a card's playlist, and keeps the card's title", async () => {
    open({ title: "From the card", isUserPlaylist: false });
    await screen.findByText("From the card");
    await waitFor(() => expect(screen.getByText("(1:02:00)")).toBeTruthy());
    expect(screen.queryByText("From the server")).toBeNull();
    expect(api.getPlaylistDetails).toHaveBeenCalledTimes(1);
  });

  it("shows a public playlist from the sidebar as public", async () => {
    const store = signedIn(42);
    store.set(userPlaylistsAtom, [
      { uuid: "p", title: "Mine", accessType: "PUBLIC" } as Playlist,
    ]);
    open({ title: "Mine", isUserPlaylist: true }, store);
    await screen.findByRole("button", { name: /make.*private/i });
    expect(api.getPlaylistDetails).toHaveBeenCalledTimes(1);
  });

  it("asks for suggestions only once the songs are there", async () => {
    const songs = deferred<ReturnType<typeof page>>();
    api.getPlaylistTracksPage.mockReturnValue(songs.promise);
    open();
    await settle();
    expect(api.getPlaylistTracksPage).toHaveBeenCalledTimes(1);
    expect(api.getPlaylistRecommendations).not.toHaveBeenCalled();

    await act(async () => songs.resolve(page(0, 1, 1)));
    await screen.findByText("Recommended Tracks");
    expect(api.getPlaylistRecommendations).toHaveBeenCalledTimes(1);
  });

  it("waits with them until a long playlist is complete", async () => {
    api.getPlaylistTracksPage.mockImplementation((_id: string, at: number) =>
      Promise.resolve(at === 0 ? page(0, 100, 150) : page(100, 50, 150)),
    );
    open();
    await waitFor(() => expect(listProps.onLoadMore).toBeTruthy());
    await settle();
    expect(api.getPlaylistRecommendations).not.toHaveBeenCalled();

    await act(async () => listProps.onLoadMore!());
    await screen.findByText("Recommended Tracks");
    expect(api.getPlaylistRecommendations).toHaveBeenCalledTimes(1);
  });

  it("asks for no suggestions for an empty playlist", async () => {
    api.getPlaylistTracksPage.mockResolvedValue(page(0, 0, 0));
    open();
    await screen.findByText("From the server");
    await settle();
    expect(api.getPlaylistRecommendations).not.toHaveBeenCalled();
  });
});
