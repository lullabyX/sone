import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { Provider } from "jotai";
import { invoke } from "@tauri-apps/api/core";
import { ToastProvider } from "../contexts/ToastContext";
import {
  TrackSelectionProvider,
  type SelectionScopeOptions,
} from "../contexts/TrackSelectionContext";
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
    navigateToMix: vi.fn(),
  }),
}));
vi.mock("./AddToPlaylistMenu", () => ({ default: () => null }));

import TrackList from "./TrackList";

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

function setup(tracks: Track[], options: SelectionScopeOptions = {}) {
  const utils = render(
    <Provider store={signedIn(42)}>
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
  return { ...utils, row, pick, selected };
}

const item = (label: string) =>
  (screen.queryByText(label, { selector: "span" })?.closest("button") ??
    null) as HTMLButtonElement | null;
const labels = () =>
  Array.from(document.querySelectorAll("button"))
    .map((b) => b.textContent ?? "")
    .filter((t) => /^(Move to|Remove from)/.test(t));

beforeEach(() => {
  localStorage.clear();
  vi.mocked(invoke).mockReset();
  vi.mocked(invoke).mockImplementation(() => Promise.resolve(undefined));
});

afterEach(cleanup);

describe("SelectionContextMenu move", () => {
  it("moves the selection to the top or bottom, above remove", () => {
    const reorder = fakeReorder();
    const tracks = [mkTrack(1), mkTrack(2), mkTrack(3)];
    const { row, pick, selected } = setup(tracks, {
      playlistId: "p",
      isUserPlaylist: true,
      reorder,
    });
    pick("entry-3", "entry-1");
    fireEvent.contextMenu(row("entry-1"));
    expect(screen.getByText("2 songs")).toBeTruthy();
    expect(labels()).toEqual([
      "Move to top",
      "Move to bottom",
      "Remove from playlist",
    ]);
    fireEvent.click(item("Move to top")!);
    expect(reorder.moveToTop).toHaveBeenCalledWith([tracks[0], tracks[2]]);
    expect(screen.queryByText("2 songs")).toBeNull();
    expect(selected()).toEqual(["entry-1", "entry-3"]);

    fireEvent.contextMenu(row("entry-1"));
    fireEvent.click(item("Move to bottom")!);
    expect(reorder.moveToBottom).toHaveBeenCalledWith([tracks[0], tracks[2]]);
  });

  it("is disabled outside playlist order", () => {
    const reorder = fakeReorder(false);
    const { row, pick } = setup([mkTrack(1), mkTrack(2)], {
      playlistId: "p",
      isUserPlaylist: true,
      reorder,
    });
    pick("entry-1", "entry-2");
    fireEvent.contextMenu(row("entry-1"));
    for (const label of ["Move to top", "Move to bottom"]) {
      expect(item(label)!.disabled).toBe(true);
      expect(item(label)!.title).toBe("Only in playlist order");
    }
    fireEvent.click(item("Move to top")!);
    expect(reorder.moveToTop).not.toHaveBeenCalled();
  });

  it("is absent without reorder", () => {
    const { row, pick } = setup([mkTrack(1), mkTrack(2)], {
      playlistId: "p",
      isUserPlaylist: true,
    });
    pick("entry-1", "entry-2");
    fireEvent.contextMenu(row("entry-1"));
    expect(item("Remove from playlist")).not.toBeNull();
    expect(item("Move to top")).toBeNull();
    expect(item("Move to bottom")).toBeNull();
  });
});
