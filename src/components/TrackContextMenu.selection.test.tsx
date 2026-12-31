import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { Provider } from "jotai";
import { useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import { ToastProvider } from "../contexts/ToastContext";
import {
  TrackSelectionProvider,
  type SelectionScopeOptions,
} from "../contexts/TrackSelectionContext";
import { manualQueueAtom } from "../atoms/playback";
import { favoriteTrackIdsAtom } from "../atoms/favorites";
import type { PlaylistReorder } from "../hooks/usePlaylistReorder";
import { LOCAL, localSong } from "../lib/localLibrary.fixture";
import type { Track } from "../types";
import { deferred, mkTrack, signedIn } from "./tv/tvTestUtils";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => Promise.resolve(undefined)),
}));
vi.mock("../hooks/useNavigation", () => ({
  useNavigation: () => ({
    navigateToAlbum: vi.fn(),
    navigateToArtist: vi.fn(),
    navigateToMix: vi.fn(),
  }),
}));

const addMenu = vi.hoisted(() => ({ trackIds: null as number[] | null }));
vi.mock("./AddToPlaylistMenu", () => ({
  default: (p: { trackIds: number[] }) => {
    addMenu.trackIds = p.trackIds;
    return <div data-testid="add-to-playlist-menu" />;
  },
}));

import TrackList from "./TrackList";
import TrackContextMenu from "./TrackContextMenu";

function setup(tracks: Track[], options: SelectionScopeOptions = {}) {
  const store = signedIn(42);
  const utils = render(
    <Provider store={store}>
      <ToastProvider>
        <TrackSelectionProvider scopeId="page" options={options}>
          <TrackList
            tracks={tracks}
            onPlay={vi.fn()}
            playlistId={options.playlistId}
            isUserPlaylist={options.isUserPlaylist}
          />
        </TrackSelectionProvider>
      </ToastProvider>
    </Provider>,
  );
  const row = (key: string) =>
    utils.container.querySelector(`[data-row-key="${key}"]`) as HTMLElement;
  const pick = (...keys: string[]) =>
    keys.forEach((k) => fireEvent.click(row(k), { ctrlKey: true }));
  const selected = () =>
    Array.from(utils.container.querySelectorAll("[data-selected='true']")).map(
      (r) => r.getAttribute("data-row-key"),
    );
  return { ...utils, store, row, pick, selected };
}

const item = (label: string) =>
  screen.queryByText(label, { selector: "span" })?.closest("button") ?? null;
const labels = () =>
  Array.from(document.querySelectorAll("button"))
    .map((b) => b.textContent ?? "")
    .filter((t) => /^(Move to|Remove from)/.test(t));
function fakeReorder(enabled = true) {
  return {
    enabled,
    blockedReason: enabled ? null : "Only in playlist order",
    sortLabel: null,
    moveBefore: vi.fn(() => Promise.resolve()),
    moveToTop: vi.fn(() => Promise.resolve()),
    moveToBottom: vi.fn(() => Promise.resolve()),
    nudge: vi.fn(),
    flush: vi.fn(() => Promise.resolve()),
  } satisfies PlaylistReorder;
}
const esc = () => fireEvent.keyDown(window, { key: "Escape", code: "Escape" });

beforeEach(() => {
  localStorage.clear();
  vi.mocked(invoke).mockReset();
  vi.mocked(invoke).mockImplementation(() => Promise.resolve(undefined));
  addMenu.trackIds = null;
});

afterEach(() => {
  cleanup();
});

describe("TrackContextMenu selection", () => {
  it("menu offers select and it selects the row", () => {
    const { row, selected } = setup([mkTrack(1), mkTrack(2)]);
    fireEvent.contextMenu(row("entry-2"));
    const select = item("Select");
    expect(select).not.toBeNull();
    expect(screen.getByText("Ctrl+Click").className).toContain(
      "text-th-text-faint",
    );
    fireEvent.click(select!);
    expect(selected()).toEqual(["entry-2"]);
    expect(item("Share")).toBeNull();
  });

  it("right click on a selected row opens the bulk menu", () => {
    const { store, row, pick } = setup([mkTrack(1), mkTrack(2), mkTrack(3)]);
    store.set(manualQueueAtom, [mkTrack(9)]);
    pick("entry-3", "entry-1");
    fireEvent.contextMenu(row("entry-3"));
    const header = screen.getByText("2 songs");
    expect(header.className).toContain("uppercase");
    expect(header.className).toContain("text-th-accent");
    expect(item("Add to play queue")).not.toBeNull();
    expect(item("Add to playlist")).not.toBeNull();
    expect(item("Love all")).not.toBeNull();
    expect(item("Share")).toBeNull();
    expect(item("Select")).toBeNull();
    fireEvent.click(item("Play next")!);
    expect(store.get(manualQueueAtom).map((t) => t.id)).toEqual([1, 3, 9]);
    expect(screen.queryByText("2 songs")).toBeNull();
  });

  it("right click on an unselected row keeps the song menu", () => {
    const { row, pick, selected } = setup([mkTrack(1), mkTrack(2)]);
    pick("entry-1");
    fireEvent.contextMenu(row("entry-2"));
    expect(item("Share")).not.toBeNull();
    expect(screen.queryByText(/^\d+ songs?$/)).toBeNull();
    expect(selected()).toEqual(["entry-1"]);
  });

  it("standalone song menu has no select", () => {
    function Standalone() {
      const ref = useRef<HTMLButtonElement>(null);
      return (
        <TrackContextMenu
          track={mkTrack(1)}
          index={0}
          anchorRef={ref}
          onClose={vi.fn()}
        />
      );
    }
    render(
      <Provider store={signedIn(42)}>
        <ToastProvider>
          <Standalone />
        </ToastProvider>
      </Provider>,
    );
    expect(item("Share")).not.toBeNull();
    expect(item("Select")).toBeNull();
    cleanup();
    render(
      <Provider store={signedIn(42)}>
        <ToastProvider>
          <TrackSelectionProvider scopeId="page">
            <Standalone />
          </TrackSelectionProvider>
        </ToastProvider>
      </Provider>,
    );
    expect(item("Share")).not.toBeNull();
    expect(item("Select")).toBeNull();
  });

  it("the dots menu of a selected row offers deselect", () => {
    const { row, pick, selected } = setup([mkTrack(1), mkTrack(2)]);
    pick("entry-1", "entry-2");
    fireEvent.click(
      row("entry-2").querySelector('[title="More options"]') as HTMLElement,
    );
    expect(item("Share")).not.toBeNull();
    fireEvent.click(item("Deselect")!);
    expect(selected()).toEqual(["entry-1"]);
  });

  it("select is hidden for an unavailable row", () => {
    const { row } = setup([mkTrack(1), mkTrack(2, { streamReady: false })]);
    fireEvent.contextMenu(row("entry-2"));
    expect(item("Share")).not.toBeNull();
    expect(item("Select")).toBeNull();
  });

  it("bulk menu offers remove only on your own playlist", () => {
    const own = setup([mkTrack(1), mkTrack(2)], {
      playlistId: "pl-1",
      isUserPlaylist: true,
    });
    own.pick("entry-1", "entry-2");
    fireEvent.contextMenu(own.row("entry-1"));
    expect(item("Remove from playlist")).not.toBeNull();
    cleanup();

    const other = setup([mkTrack(1), mkTrack(2)], { playlistId: "pl-1" });
    other.pick("entry-1", "entry-2");
    fireEvent.contextMenu(other.row("entry-1"));
    expect(screen.getByText("2 songs")).not.toBeNull();
    expect(item("Remove from playlist")).toBeNull();
  });

  it("bulk love label follows the selection", () => {
    const { store, row, pick } = setup([mkTrack(1), mkTrack(2)]);
    store.set(favoriteTrackIdsAtom, new Set([1, 2]));
    pick("entry-1", "entry-2");
    fireEvent.contextMenu(row("entry-1"));
    expect(item("Unlove all")).not.toBeNull();
    expect(item("Love all")).toBeNull();
  });

  it("bulk add to playlist sends a duplicated song once", () => {
    const tracks = [
      mkTrack(7, { itemUuid: "e-a" }),
      mkTrack(7, { itemUuid: "e-b" }),
      mkTrack(1),
    ];
    const { row, pick } = setup(tracks);
    pick("e-a", "e-b", "entry-1");
    fireEvent.contextMenu(row("e-b"));
    fireEvent.click(item("Add to playlist")!);
    expect(screen.getByTestId("add-to-playlist-menu")).not.toBeNull();
    expect(addMenu.trackIds).toEqual([7, 1]);
  });

  it("esc closes the bulk menu before clearing the selection", () => {
    const { row, pick, selected } = setup([mkTrack(1), mkTrack(2)]);
    pick("entry-1", "entry-2");
    fireEvent.contextMenu(row("entry-2"));
    expect(screen.queryByText("2 songs")).not.toBeNull();
    act(() => esc());
    expect(screen.queryByText("2 songs")).toBeNull();
    expect(selected()).toEqual(["entry-1", "entry-2"]);
    act(() => esc());
    expect(selected()).toEqual([]);
  });
});

it("queues a local song from its local album", () => {
  const album = { id: 2 ** 52 + 1, title: "Mine" };
  const { store, row } = setup([mkTrack(2 ** 52, { album })]);
  for (const action of ["Play next", "Add to play queue"]) {
    fireEvent.contextMenu(row(`entry-${2 ** 52}`));
    fireEvent.click(item(action)!);
  }
  const source = { type: "local-album", id: album.id, name: "Mine" };
  expect(store.get(manualQueueAtom)).toMatchObject([
    { _source: source },
    { _source: source },
  ]);
});

it("the bulk menu of local songs only queues them", () => {
  const { store, row, pick } = setup([localSong(1), localSong(2)]);
  pick(`t${LOCAL + 1}`, `t${LOCAL + 2}`);
  fireEvent.contextMenu(row(`t${LOCAL + 1}`));
  const menu = screen.getByText("2 songs").parentElement!;
  expect(
    [...menu.querySelectorAll("button")].map((b) => b.textContent),
  ).toEqual(["Play next", "Add to play queue"]);
  fireEvent.click(item("Play next")!);
  expect(store.get(manualQueueAtom).map((t) => t.id)).toEqual([
    LOCAL + 1,
    LOCAL + 2,
  ]);
});

describe("TrackContextMenu move", () => {
  it("moves that one song on your own playlist, above remove", () => {
    const reorder = fakeReorder();
    const tracks = [mkTrack(1), mkTrack(2), mkTrack(3)];
    const { row, pick, selected } = setup(tracks, {
      playlistId: "p",
      isUserPlaylist: true,
      reorder,
    });
    pick("entry-1");
    fireEvent.contextMenu(row("entry-2"));
    expect(item("Share")).not.toBeNull();
    expect(labels()).toEqual([
      "Move to top",
      "Move to bottom",
      "Remove from playlist",
    ]);
    fireEvent.click(item("Move to bottom")!);
    expect(reorder.moveToBottom).toHaveBeenCalledWith([tracks[1]]);
    expect(item("Share")).toBeNull();
    expect(selected()).toEqual(["entry-1"]);

    fireEvent.contextMenu(row("entry-3"));
    fireEvent.click(item("Move to top")!);
    expect(reorder.moveToTop).toHaveBeenCalledWith([tracks[2]]);
  });

  it("remove sends a pending move first", async () => {
    const reorder = fakeReorder();
    const flushed = deferred<void>();
    reorder.flush.mockImplementation(() => flushed.promise);
    const removals = () =>
      vi
        .mocked(invoke)
        .mock.calls.filter(([cmd]) => cmd === "remove_track_from_playlist");
    const { row } = setup([mkTrack(1), mkTrack(2)], {
      playlistId: "p",
      isUserPlaylist: true,
      reorder,
    });
    fireEvent.contextMenu(row("entry-2"));
    fireEvent.click(item("Remove from playlist")!);
    await act(async () => {});
    expect(reorder.flush).toHaveBeenCalledTimes(1);
    expect(removals()).toHaveLength(0);

    await act(async () => flushed.resolve());
    await vi.waitFor(() => expect(removals()).toHaveLength(1));
  });

  it("is disabled outside playlist order", () => {
    const reorder = fakeReorder(false);
    const { row } = setup([mkTrack(1), mkTrack(2)], {
      playlistId: "p",
      isUserPlaylist: true,
      reorder,
    });
    fireEvent.contextMenu(row("entry-2"));
    expect((item("Move to top") as HTMLButtonElement).disabled).toBe(true);
    expect((item("Move to top") as HTMLButtonElement).title).toBe(
      "Only in playlist order",
    );
    fireEvent.click(item("Move to top")!);
    expect(reorder.moveToTop).not.toHaveBeenCalled();
  });

  it("is absent without reorder", () => {
    const { row } = setup([mkTrack(1), mkTrack(2)], {
      playlistId: "p",
      isUserPlaylist: true,
    });
    fireEvent.contextMenu(row("entry-2"));
    expect(item("Remove from playlist")).not.toBeNull();
    expect(item("Move to top")).toBeNull();
  });
});
