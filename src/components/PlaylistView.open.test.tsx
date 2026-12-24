import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { createStore, Provider } from "jotai";
import type { ComponentProps } from "react";
import { ToastProvider } from "../contexts/ToastContext";
import { authTokensAtom } from "../atoms/auth";
import { userPlaylistsAtom } from "../atoms/playlists";
import type { Playlist } from "../types";
import {
  __resetPlaylistEditsForTests,
  queuePlaylistEdit,
} from "../lib/playlistEdits";
import { mkTrack, range, signedIn } from "./tv/tvTestUtils";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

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

interface ListProps {
  sortable?: boolean;
  onLoadMore?: () => void;
  onSort?: (column: string, direction: "ASC" | "DESC") => void;
}
let listProps: ListProps = {};
vi.mock("./TrackList", () => ({
  default: (props: ListProps) => {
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

type Info = ComponentProps<typeof PlaylistView>["playlistInfo"];

function open(playlistInfo?: Info, store = signedIn(42)) {
  const ui = (info?: Info) => (
    <Provider store={store}>
      <ToastProvider>
        <PlaylistView playlistId="p" playlistInfo={info} onBack={vi.fn()} />
      </ToastProvider>
    </Provider>
  );
  const view = render(ui(playlistInfo));
  return { reopen: (info?: Info) => view.rerender(ui(info)) };
}

const editButton = () => screen.getByRole("button", { name: "Edit playlist" });
const accessButton = (to: "private" | "public") =>
  screen.queryByRole("button", { name: new RegExp(`make.*${to}`, "i") });

const updates = () =>
  invoke.mock.calls.filter(([c]) => c === "update_playlist").map(([, a]) => a);
function rename(from: string, to: string) {
  fireEvent.change(screen.getByDisplayValue(from), { target: { value: to } });
  fireEvent.click(screen.getByRole("button", { name: /^save/i }));
}

describe("Opening a playlist", () => {
  beforeEach(() => {
    for (const m of Object.values(api)) m.mockReset();
    listProps = {};
    __resetPlaylistEditsForTests();
    invoke.mockReset();
    invoke.mockResolvedValue(undefined);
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

  it("keeps them while the playlist loads in another order", async () => {
    open();
    await screen.findByText("Recommended Tracks");
    api.getPlaylistTracksPage.mockResolvedValue(page(0, 100, 150));
    await act(async () => listProps.onSort!("NAME", "ASC"));
    await waitFor(() =>
      expect(screen.queryByText("Recommended Tracks")).toBeNull(),
    );

    await act(async () => listProps.onLoadMore!());
    await screen.findByText("Recommended Tracks");
    expect(api.getPlaylistRecommendations).toHaveBeenCalledTimes(1);
  });

  it("knows the playlist is the user's own once the sign-in is restored", async () => {
    const store = createStore();
    open(undefined, store);
    await screen.findByText("From the server");
    expect(screen.queryByRole("button", { name: "Edit playlist" })).toBeNull();

    await act(async () =>
      store.set(authTokensAtom, signedIn(42).get(authTokensAtom)),
    );
    await screen.findByRole("button", { name: "Edit playlist" });
  });

  it("hides the visibility until it is known, and an edit leaves it alone", async () => {
    const details = deferred<unknown>();
    api.getPlaylistDetails.mockReturnValue(details.promise);
    open({ title: "Mine", isUserPlaylist: true });
    await screen.findByText("Mine");
    expect(accessButton("public")).toBeNull();
    expect(accessButton("private")).toBeNull();

    fireEvent.click(editButton());
    rename("Mine", "Renamed");
    await waitFor(() =>
      expect(updates()).toEqual([{ playlistId: "p", title: "Renamed" }]),
    );
    await act(async () => details.resolve({ uuid: "p", accessType: "PUBLIC" }));
    expect(accessButton("private")).toBeTruthy();
  });

  it("an edit doesn't bring back an outdated visibility", async () => {
    const details = deferred<unknown>();
    api.getPlaylistDetails.mockReturnValue(details.promise);
    const store = signedIn(42);
    store.set(userPlaylistsAtom, [
      { uuid: "p", title: "Mine", accessType: "PUBLIC" } as Playlist,
    ]);
    open({ title: "Mine", isUserPlaylist: true }, store);
    await screen.findByText("Mine");
    fireEvent.click(editButton());
    await act(async () =>
      details.resolve({ uuid: "p", accessType: "UNLISTED" }),
    );
    rename("Mine", "Renamed");
    await waitFor(() =>
      expect(updates()).toEqual([{ playlistId: "p", title: "Renamed" }]),
    );
  });

  it("a visibility change after a rename keeps the new name", async () => {
    const store = signedIn(42);
    const info = { title: "Mine", isUserPlaylist: true };
    open(info, store);
    await waitFor(() => expect(accessButton("private")).toBeTruthy());
    fireEvent.click(editButton());
    rename("Mine", "Renamed");
    await screen.findByText("Renamed");
    cleanup();

    open(info, store);
    await screen.findByText("Renamed");
    await waitFor(() => expect(accessButton("private")).toBeTruthy());
    fireEvent.click(accessButton("private")!);
    await waitFor(() =>
      expect(updates().slice(-1)[0]).toEqual({
        playlistId: "p",
        accessType: "UNLISTED",
      }),
    );
  });

  it("uses the visibility the sidebar knows when the details fail", async () => {
    api.getPlaylistDetails.mockRejectedValue(new Error("offline"));
    const store = signedIn(42);
    store.set(userPlaylistsAtom, [
      { uuid: "p", title: "Mine", accessType: "PUBLIC" } as Playlist,
    ]);
    open({ title: "Mine", isUserPlaylist: true }, store);
    await screen.findByText("Mine");
    expect(accessButton("private")).toBeTruthy();
  });

  it("keeps a new visibility when older details arrive before it is saved", async () => {
    const { reopen } = open({ title: "Mine", isUserPlaylist: true });
    await waitFor(() => expect(accessButton("private")).toBeTruthy());
    const cover = deferred<void>();
    void queuePlaylistEdit("p", () => cover.promise, { details: true });

    fireEvent.click(accessButton("private")!);
    reopen({ title: "Mine", isUserPlaylist: true });
    await settle();
    expect(api.getPlaylistDetails).toHaveBeenCalledTimes(2);
    expect(accessButton("public")).toBeTruthy();

    await act(async () => cover.resolve());
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith(
        "update_playlist",
        expect.objectContaining({ accessType: "UNLISTED" }),
      ),
    );
    await settle();
    expect(accessButton("public")).toBeTruthy();
  });
});
