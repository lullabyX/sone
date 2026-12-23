import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { Provider } from "jotai";
import { invoke } from "@tauri-apps/api/core";
import { ToastProvider } from "../contexts/ToastContext";
import { trackSortPrefsAtom } from "../atoms/favorites";
import { PageScrollProvider } from "../contexts/PageScrollContext";
import {
  __resetPlaylistEditsForTests,
  markPlaylistChanged,
} from "../lib/playlistEdits";
import type { PlaylistReorder } from "../hooks/usePlaylistReorder";
import type { Track } from "../types";
import { mkTrack, signedIn } from "./tv/tvTestUtils";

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
  invalidateCache: vi.fn(),
}));

vi.mock("../api/tidal", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../api/tidal")>()),
  ...api,
}));

const list = vi.hoisted(() => ({
  reorder: undefined as PlaylistReorder | undefined,
}));
vi.mock("./TrackList", () => ({
  default: (p: { tracks: Track[]; reorder?: PlaylistReorder }) => {
    list.reorder = p.reorder;
    return (
      <ol data-testid="rows">
        {p.tracks.map((t) => (
          <li key={t.itemUuid}>{t.title}</li>
        ))}
      </ol>
    );
  },
}));

import PlaylistView from "./PlaylistView";

const entries = [
  mkTrack(1, { title: "Alpha" }),
  mkTrack(2, { title: "Beta" }),
  mkTrack(3, { title: "Gamma" }),
];

const titles = () =>
  Array.from(screen.getByTestId("rows").children).map((li) => li.textContent);

const moves = () =>
  vi.mocked(invoke).mock.calls.filter(([c]) => c === "move_playlist_entries");

function renderPlaylist(store = signedIn(42)) {
  const scroller = document.createElement("div");
  document.body.appendChild(scroller);
  return render(
    <Provider store={store}>
      <PageScrollProvider element={scroller}>
        <ToastProvider>
          <PlaylistView playlistId="p" onBack={vi.fn()} />
        </ToastProvider>
      </PageScrollProvider>
    </Provider>,
  );
}

describe("PlaylistView reorder", () => {
  beforeEach(() => {
    for (const m of Object.values(api)) m.mockReset();
    vi.mocked(invoke).mockReset();
    vi.mocked(invoke).mockImplementation(async (cmd: string) =>
      cmd === "move_playlist_entries" ? { moved: 1, error: null } : undefined,
    );
    __resetPlaylistEditsForTests();
    list.reorder = undefined;
    api.getPlaylistDetails.mockResolvedValue({
      uuid: "p",
      title: "P",
      numberOfTracks: 3,
      creator: { id: 42 },
    });
    api.getPlaylistRecommendations.mockResolvedValue({ items: [] });
    api.getPlaylistTracksPage.mockImplementation(
      (_id: string, offset: number, limit: number) =>
        Promise.resolve({
          items: entries.slice(offset, offset + limit),
          totalNumberOfItems: entries.length,
          offset,
          limit,
        }),
    );
  });

  afterEach(() => {
    cleanup();
    localStorage.clear();
  });

  it("its own move shows at once and doesn't reload the rows", async () => {
    renderPlaylist();
    await screen.findByText("Gamma");
    await waitFor(() => expect(list.reorder?.enabled).toBe(true));
    const loads = api.getPlaylistTracksPage.mock.calls.length;

    await act(() => list.reorder!.moveToTop([entries[2]]));

    expect(titles()).toEqual(["Gamma", "Alpha", "Beta"]);
    await screen.findByText("Moved 1 song");
    expect(moves()).toHaveLength(1);
    expect(api.getPlaylistTracksPage).toHaveBeenCalledTimes(loads);
  });

  it("a write made elsewhere still reloads the rows", async () => {
    renderPlaylist();
    await screen.findByText("Gamma");
    const loads = api.getPlaylistTracksPage.mock.calls.length;

    act(() => markPlaylistChanged("p"));

    await waitFor(() =>
      expect(api.getPlaylistTracksPage.mock.calls.length).toBeGreaterThan(
        loads,
      ),
    );
  });

  it("the chip says custom order on your own playlist and hides while filtering", async () => {
    renderPlaylist();
    await screen.findByText("Gamma");
    await screen.findByText("Custom order · drag to rearrange");

    fireEvent.change(screen.getByPlaceholderText(/Filter playlist/), {
      target: { value: "alp" },
    });
    await waitFor(() =>
      expect(screen.queryByText(/Custom order|Sorted by/)).toBeNull(),
    );
  });

  it("when sorted the chip goes back to custom order", async () => {
    const store = signedIn(42);
    store.set(trackSortPrefsAtom, { p: { order: "ARTIST", direction: "ASC" } });
    renderPlaylist(store);
    await screen.findByText("Gamma");
    expect(screen.getByText(/Sorted by Artist/)).toBeTruthy();

    fireEvent.click(
      screen.getByRole("button", { name: "Back to custom order" }),
    );
    await screen.findByText("Custom order · drag to rearrange");
    expect(store.get(trackSortPrefsAtom).p).toBeUndefined();
  });

  it("no chip on someone else's playlist", async () => {
    api.getPlaylistDetails.mockResolvedValue({
      uuid: "p",
      title: "P",
      numberOfTracks: 3,
      creator: { id: 7 },
    });
    renderPlaylist();
    await screen.findByText("Gamma");
    await waitFor(() => expect(list.reorder).toBeUndefined());
    expect(screen.queryByText(/Custom order|Sorted by/)).toBeNull();
  });
});
