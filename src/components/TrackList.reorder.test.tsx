import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render } from "@testing-library/react";
import { Provider, createStore } from "jotai";
import type { PropsWithChildren } from "react";
import { rowDragActiveAtom } from "../atoms/ui";
import { DISMISS_PRIORITY } from "../lib/dismissStack";
import { shortcutsAtom, DEFAULT_BINDINGS } from "../lib/shortcuts";
import { useEscapeDismiss } from "../hooks/useEscapeDismiss";
import type { PlaylistReorder } from "../hooks/usePlaylistReorder";
import type { Track } from "../types";
import { mkTrack } from "./tv/tvTestUtils";

const toast = vi.hoisted(() => ({ showToast: vi.fn() }));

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
vi.mock("../hooks/useFavorites", () => ({
  useFavorites: () => ({
    favoriteTrackIds: new Set<number>(),
    addFavoriteTrack: vi.fn(),
    removeFavoriteTrack: vi.fn(),
  }),
}));
vi.mock("../hooks/usePlaybackActions", () => ({
  usePlaybackActions: () => ({ addToQueue: vi.fn(), playNextInQueue: vi.fn() }),
}));
vi.mock("../hooks/usePlaylists", () => ({
  usePlaylists: () => ({ removeTrackFromPlaylist: vi.fn() }),
}));
vi.mock("../contexts/ToastContext", () => ({
  useToast: () => toast,
  ToastProvider: ({ children }: PropsWithChildren) => children,
}));

import TrackList from "./TrackList";
import { useClosedByLayers } from "./equalizer/useClosedByLayers";

const ROW = 60;

function fakeReorder(over: Partial<PlaylistReorder> = {}): PlaylistReorder {
  return {
    enabled: true,
    blockedReason: null,
    sortLabel: null,
    moveBefore: vi.fn(() => Promise.resolve()),
    moveToTop: vi.fn(() => Promise.resolve()),
    moveToBottom: vi.fn(() => Promise.resolve()),
    nudge: vi.fn(),
    flush: vi.fn(() => Promise.resolve()),
    ...over,
  };
}

// Row N (key entry-N) spans [(N-1)*60, N*60).
function rowRects() {
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(
    function (this: Element) {
      const key = this.getAttribute("data-row-key");
      const n = key ? Number(key.split("-")[1]) - 1 : 0;
      const top = key ? n * ROW : 0;
      const height = key ? ROW : 0;
      return {
        top,
        bottom: top + height,
        height,
        left: 0,
        right: 800,
        width: 800,
        x: 0,
        y: top,
        toJSON: () => ({}),
      } as DOMRect;
    },
  );
}

function setup(
  tracks: Track[],
  reorder: PlaylistReorder | undefined,
  extra: { context?: "album" | "favorites" | "playlist" } = {},
) {
  const onPlay = vi.fn();
  const store = createStore();
  const utils = render(
    <Provider store={store}>
      <input aria-label="Filter" />
      <TrackList
        tracks={tracks}
        onPlay={onPlay}
        reorder={reorder}
        context={extra.context}
      />
    </Provider>,
  );
  const row = (n: number) =>
    utils.container.querySelector(`[data-row-key="entry-${n}"]`) as HTMLElement;
  const selected = () =>
    Array.from(utils.container.querySelectorAll('[data-selected="true"]')).map(
      (r) => r.getAttribute("data-row-key"),
    );
  return { ...utils, onPlay, store, row, selected };
}

/** The full equalizer editor, as far as other layers see it. */
function Editor({ onClose }: { onClose: () => void }) {
  useEscapeDismiss(true, onClose, DISMISS_PRIORITY.equalizer);
  useClosedByLayers(onClose);
  return null;
}

const at = (y: number) => ({ clientX: 100, clientY: y, pointerId: 1 });

/** Presses on `el` at y, moves to each of `ys`, releases at the last and
 *  clicks `el` (the click a real release makes). */
function drag(el: HTMLElement, from: number, ...ys: number[]) {
  fireEvent.pointerDown(el, { ...at(from), button: 0 });
  for (const y of ys) fireEvent.pointerMove(window, at(y));
  fireEvent.pointerUp(window, at(ys[ys.length - 1] ?? from));
  fireEvent.click(el);
}

const altArrow = (
  code: "ArrowUp" | "ArrowDown",
  target: Element = document.body,
) => fireEvent.keyDown(target, { key: code, code, altKey: true });

describe("TrackList drag to rearrange", () => {
  const tracks = [1, 2, 3, 4, 5].map((i) => mkTrack(i));

  beforeEach(() => {
    localStorage.clear();
    toast.showToast.mockClear();
    rowRects();
  });
  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it("leaves the equalizer open, and Escape cancels only the drag", () => {
    const reorder = fakeReorder();
    const onClose = vi.fn();
    render(<Editor onClose={onClose} />);
    const { row, store } = setup(tracks, reorder);
    fireEvent.pointerDown(row(1), { ...at(30), button: 0 });
    fireEvent.pointerMove(window, at(170));
    expect(store.get(rowDragActiveAtom)).toBe(true);
    fireEvent.keyDown(window, { key: "Escape" });
    expect(store.get(rowDragActiveAtom)).toBe(false);
    expect(onClose).not.toHaveBeenCalled();
    fireEvent.pointerUp(window, at(170));
    expect(reorder.moveBefore).not.toHaveBeenCalled();
    fireEvent.keyDown(window, { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("drags a row before another without playing", () => {
    const reorder = fakeReorder();
    const { row, onPlay } = setup(tracks, reorder);
    drag(row(1), 30, 40, 130);
    expect(reorder.moveBefore).toHaveBeenCalledWith([tracks[0]], tracks[2]);
    expect(onPlay).not.toHaveBeenCalled();
  });

  it("drops after the last row", () => {
    const reorder = fakeReorder();
    const { row } = setup(tracks, reorder);
    drag(row(2), 90, 100, 290);
    expect(reorder.moveBefore).toHaveBeenCalledWith([tracks[1]], null);
  });

  it("a small wobble is still a click", () => {
    const reorder = fakeReorder();
    const { row, onPlay } = setup(tracks, reorder);
    drag(row(1), 30, 32);
    expect(reorder.moveBefore).not.toHaveBeenCalled();
    expect(onPlay).toHaveBeenCalledWith(tracks[0], 0);
  });

  it("dragging a selected row carries the whole selection in list order", () => {
    const reorder = fakeReorder();
    const { row, onPlay, selected } = setup(tracks, reorder);
    fireEvent.click(row(4), { ctrlKey: true });
    fireEvent.click(row(1), { ctrlKey: true });
    drag(row(4), 210, 220, 130);
    expect(reorder.moveBefore).toHaveBeenCalledWith(
      [tracks[0], tracks[3]],
      tracks[2],
    );
    expect(onPlay).not.toHaveBeenCalled();
    expect(selected()).toEqual(["entry-1", "entry-4"]);
  });

  it("dragging an unselected row carries only it and keeps the selection", () => {
    const reorder = fakeReorder();
    const { row, selected } = setup(tracks, reorder);
    fireEvent.click(row(4), { ctrlKey: true });
    drag(row(2), 90, 100, 250);
    expect(reorder.moveBefore).toHaveBeenCalledWith([tracks[1]], tracks[4]);
    expect(selected()).toEqual(["entry-4"]);
  });

  it("shows the card and hides the pill while dragging", () => {
    const reorder = fakeReorder();
    const { row, store } = setup(tracks, reorder);
    fireEvent.click(row(1), { ctrlKey: true });
    fireEvent.click(row(2), { ctrlKey: true });
    fireEvent.pointerDown(row(1), { ...at(30), button: 0 });
    fireEvent.pointerMove(window, at(45));
    expect(store.get(rowDragActiveAtom)).toBe(true);
    const card = document.querySelector("[data-drag-card]");
    expect(card?.textContent).toBe("2 songs");
    fireEvent.pointerUp(window, at(45));
    expect(store.get(rowDragActiveAtom)).toBe(false);
    expect(document.querySelector("[data-drag-card]")).toBeNull();
  });

  it("the card names a single song", () => {
    const { row } = setup(tracks, fakeReorder());
    fireEvent.pointerDown(row(3), { ...at(150), button: 0 });
    fireEvent.pointerMove(window, at(160));
    expect(document.querySelector("[data-drag-card]")?.textContent).toBe("T3");
    fireEvent.pointerUp(window, at(160));
  });

  it("esc cancels the drag and nothing moves or plays", () => {
    const reorder = fakeReorder();
    const { row, onPlay, store } = setup(tracks, reorder);
    fireEvent.pointerDown(row(1), { ...at(30), button: 0 });
    fireEvent.pointerMove(window, at(130));
    fireEvent.keyDown(window, { key: "Escape", code: "Escape" });
    expect(store.get(rowDragActiveAtom)).toBe(false);
    fireEvent.pointerMove(window, at(250));
    fireEvent.pointerUp(window, at(250));
    fireEvent.click(row(1));
    expect(reorder.moveBefore).not.toHaveBeenCalled();
    expect(onPlay).not.toHaveBeenCalled();
  });

  it("a press whose release was lost doesn't block the next drag", () => {
    const reorder = fakeReorder();
    const { row } = setup(tracks, reorder);
    fireEvent.pointerDown(row(5), { ...at(270), button: 0 });
    drag(row(2), 90, 100, 250);
    expect(reorder.moveBefore).toHaveBeenCalledTimes(1);
    expect(reorder.moveBefore).toHaveBeenCalledWith([tracks[1]], tracks[4]);
  });

  it("pointercancel ends the drag without moving", () => {
    const reorder = fakeReorder();
    const { row, store } = setup(tracks, reorder);
    fireEvent.pointerDown(row(1), { ...at(30), button: 0 });
    fireEvent.pointerMove(window, at(130));
    fireEvent.pointerCancel(window, at(130));
    expect(store.get(rowDragActiveAtom)).toBe(false);
    expect(reorder.moveBefore).not.toHaveBeenCalled();
  });

  it("the window losing focus cancels the drag, so the next click drops nothing", () => {
    const reorder = fakeReorder();
    const { row, store } = setup(tracks, reorder);
    fireEvent.pointerDown(row(1), { ...at(30), button: 0 });
    fireEvent.pointerMove(window, at(130));
    fireEvent.blur(window);
    expect(store.get(rowDragActiveAtom)).toBe(false);
    expect(document.querySelector("[data-drag-card]")).toBeNull();
    fireEvent.pointerMove(window, at(250));
    fireEvent.pointerUp(window, at(250));
    expect(reorder.moveBefore).not.toHaveBeenCalled();
  });

  it("losing the pointer capture cancels the drag", () => {
    const reorder = fakeReorder();
    const { row, store } = setup(tracks, reorder);
    fireEvent.pointerDown(row(1), { ...at(30), button: 0 });
    fireEvent.pointerMove(window, at(130));
    fireEvent.lostPointerCapture(row(1), { pointerId: 1 });
    expect(store.get(rowDragActiveAtom)).toBe(false);
    fireEvent.pointerMove(window, at(250));
    fireEvent.pointerUp(window, at(250));
    expect(reorder.moveBefore).not.toHaveBeenCalled();
  });

  it("modified presses, other buttons and the row's buttons don't drag", () => {
    const reorder = fakeReorder();
    const { row, getAllByTitle } = setup(tracks, reorder);
    fireEvent.pointerDown(row(1), { ...at(30), button: 0, ctrlKey: true });
    fireEvent.pointerMove(window, at(130));
    fireEvent.pointerUp(window, at(130));
    fireEvent.pointerDown(row(1), { ...at(30), button: 2 });
    fireEvent.pointerMove(window, at(130));
    fireEvent.pointerUp(window, at(130));
    fireEvent.pointerDown(getAllByTitle("Add to favorites")[0], {
      ...at(30),
      button: 0,
    });
    fireEvent.pointerMove(window, at(130));
    fireEvent.pointerUp(window, at(130));
    fireEvent.pointerDown(row(1).querySelector("[data-row-link]")!, {
      ...at(30),
      button: 0,
    });
    fireEvent.pointerMove(window, at(130));
    fireEvent.pointerUp(window, at(130));
    expect(reorder.moveBefore).not.toHaveBeenCalled();
  });

  it("outside playlist order dragging explains why and moves nothing", () => {
    const sorted = fakeReorder({
      enabled: false,
      blockedReason: "Only in playlist order",
      sortLabel: "Title",
    });
    const { row, onPlay } = setup(tracks, sorted);
    drag(row(1), 30, 40, 130);
    expect(toast.showToast).toHaveBeenCalledWith(
      "Sorted by Title — switch to playlist order to rearrange",
      "info",
    );
    expect(sorted.moveBefore).not.toHaveBeenCalled();
    expect(onPlay).not.toHaveBeenCalled();
    expect(document.querySelector("[data-drag-card]")).toBeNull();
    cleanup();

    const filtering = fakeReorder({
      enabled: false,
      blockedReason: "Only in playlist order",
    });
    const second = setup(tracks, filtering);
    drag(second.row(1), 30, 40, 130);
    expect(toast.showToast).toHaveBeenLastCalledWith(
      "Only in playlist order",
      "info",
    );
  });

  it("lists without reorder (albums, Loved Tracks) aren't drag sources", () => {
    for (const context of ["album", "favorites"] as const) {
      const { row, onPlay, store } = setup(tracks, undefined, { context });
      fireEvent.pointerDown(row(1), { ...at(30), button: 0 });
      fireEvent.pointerMove(window, at(130));
      expect(store.get(rowDragActiveAtom)).toBe(false);
      expect(document.querySelector("[data-drag-card]")).toBeNull();
      fireEvent.pointerUp(window, at(130));
      fireEvent.click(row(1));
      expect(onPlay).toHaveBeenCalledTimes(1);
      expect(toast.showToast).not.toHaveBeenCalled();
      cleanup();
    }
  });
});

describe("TrackList Alt+arrow nudges", () => {
  const tracks = [1, 2, 3].map((i) => mkTrack(i));

  beforeEach(() => {
    localStorage.clear();
    rowRects();
  });
  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it("moves the selection one step", () => {
    const reorder = fakeReorder();
    const { row } = setup(tracks, reorder);
    fireEvent.click(row(3), { ctrlKey: true });
    fireEvent.click(row(2), { ctrlKey: true });
    const up = altArrow("ArrowUp");
    expect(reorder.nudge).toHaveBeenCalledWith([tracks[1], tracks[2]], -1);
    expect(up).toBe(false);
    altArrow("ArrowDown");
    expect(reorder.nudge).toHaveBeenLastCalledWith([tracks[1], tracks[2]], 1);
  });

  it("does nothing without a selection", () => {
    const reorder = fakeReorder();
    setup(tracks, reorder);
    expect(altArrow("ArrowUp")).toBe(true);
    expect(reorder.nudge).not.toHaveBeenCalled();
  });

  it("does nothing inside the filter field", () => {
    const reorder = fakeReorder();
    const { row, getByLabelText } = setup(tracks, reorder);
    fireEvent.click(row(2), { ctrlKey: true });
    const input = getByLabelText("Filter");
    input.focus();
    altArrow("ArrowUp", input);
    expect(reorder.nudge).not.toHaveBeenCalled();
  });

  it("does nothing outside playlist order", () => {
    const reorder = fakeReorder({
      enabled: false,
      blockedReason: "Only in playlist order",
      sortLabel: "Title",
    });
    const { row } = setup(tracks, reorder);
    fireEvent.click(row(2), { ctrlKey: true });
    altArrow("ArrowUp");
    expect(reorder.nudge).not.toHaveBeenCalled();
  });

  it("leaves a user shortcut bound to it alone", () => {
    const reorder = fakeReorder();
    const { row, store } = setup(tracks, reorder);
    store.set(shortcutsAtom, {
      ...DEFAULT_BINDINGS,
      nextTrack: { code: "ArrowUp", mod: false, shift: false, alt: true },
    });
    fireEvent.click(row(2), { ctrlKey: true });
    altArrow("ArrowUp");
    expect(reorder.nudge).not.toHaveBeenCalled();
    altArrow("ArrowDown");
    expect(reorder.nudge).toHaveBeenCalledWith([tracks[1]], 1);
  });
});
