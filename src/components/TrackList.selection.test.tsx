import { afterEach, beforeEach, describe, it, expect, vi } from "vitest";
import { act, cleanup, fireEvent, render } from "@testing-library/react";
import { Provider, createStore } from "jotai";
import type { PropsWithChildren } from "react";
import { allowAiAtom, currentTrackAtom } from "../atoms/playback";
import { DEFAULT_BINDINGS, shortcutsAtom } from "../lib/shortcuts";
import type { Track } from "../types";

const nav = vi.hoisted(() => ({
  navigateToAlbum: vi.fn(),
  navigateToArtist: vi.fn(),
  navigateToMix: vi.fn(),
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => Promise.resolve(undefined)),
}));
vi.mock("../hooks/useNavigation", () => ({ useNavigation: () => nav }));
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
  useToast: () => ({ showToast: vi.fn() }),
  ToastProvider: ({ children }: PropsWithChildren) => children,
}));

import TrackList from "./TrackList";

function track(id: number, extra: Partial<Track> = {}): Track {
  return {
    id,
    title: `Track ${id}`,
    duration: 200,
    artist: { id: 1, name: "Artist" },
    artists: [{ id: 1, name: "Artist" }],
    album: { id: 10 + id, title: `Album ${id}`, cover: null },
    ...extra,
  } as unknown as Track;
}

function setup(
  tracks: Track[],
  opts: { store?: ReturnType<typeof createStore>; selectable?: boolean } = {},
) {
  const onPlay = vi.fn();
  const store = opts.store ?? createStore();
  const utils = render(
    <Provider store={store}>
      <input aria-label="Filter" />
      <TrackList tracks={tracks} onPlay={onPlay} selectable={opts.selectable} />
    </Provider>,
  );
  const row = (n: number) =>
    utils.getByText(`Track ${n}`).closest("[data-row-key]") as HTMLElement;
  const selected = () =>
    Array.from(utils.container.querySelectorAll("[data-row-key]"))
      .filter((r) => r.getAttribute("data-selected") === "true")
      .map((r) => r.textContent?.match(/Track (\d+)/)?.[1]);
  return { ...utils, onPlay, row, selected, store };
}

const ctrlA = (target: Element = document.body) =>
  fireEvent.keyDown(target, { key: "a", code: "KeyA", ctrlKey: true });
const esc = () => fireEvent.keyDown(window, { key: "Escape", code: "Escape" });

describe("TrackList selection", () => {
  beforeEach(() => {
    localStorage.clear();
    nav.navigateToAlbum.mockClear();
  });
  afterEach(cleanup);

  it("ctrl click selects without playing", () => {
    const { row, onPlay, selected } = setup([track(1), track(2)]);
    fireEvent.click(row(2), { ctrlKey: true });
    expect(onPlay).not.toHaveBeenCalled();
    expect(selected()).toEqual(["2"]);
    fireEvent.click(row(2), { ctrlKey: true });
    expect(selected()).toEqual([]);
  });

  it("plain click toggles while a selection exists and plays when empty", () => {
    const tracks = [track(1), track(2), track(3)];
    const { row, onPlay, selected } = setup(tracks);
    fireEvent.click(row(1), { ctrlKey: true });
    fireEvent.click(row(2));
    expect(selected()).toEqual(["1", "2"]);
    fireEvent.click(row(1));
    fireEvent.click(row(2));
    expect(selected()).toEqual([]);
    expect(onPlay).not.toHaveBeenCalled();
    fireEvent.click(row(3));
    expect(onPlay).toHaveBeenCalledWith(tracks[2], 2);
    expect(selected()).toEqual([]);
  });

  it("shift click selects a range", () => {
    const { row, onPlay, selected } = setup(
      [1, 2, 3, 4, 5].map((i) => track(i)),
    );
    fireEvent.click(row(2), { shiftKey: true });
    expect(selected()).toEqual(["2"]);
    fireEvent.click(row(4), { shiftKey: true });
    expect(selected()).toEqual(["2", "3", "4"]);
    fireEvent.click(row(1), { shiftKey: true });
    expect(selected()).toEqual(["1", "2"]);
    fireEvent.click(row(5), { shiftKey: true, ctrlKey: true });
    expect(selected()).toEqual(["1", "2", "3", "4", "5"]);
    expect(onPlay).not.toHaveBeenCalled();
  });

  it("ctrl+a skips unavailable rows", () => {
    const store = createStore();
    store.set(allowAiAtom, false);
    const playing = track(5, { streamReady: false });
    store.set(currentTrackAtom, playing);
    const { selected } = setup(
      [
        track(1),
        track(2, { streamReady: false }),
        track(3, { ai: true }),
        track(4),
        playing,
      ],
      { store },
    );
    expect(ctrlA()).toBe(false);
    expect(selected()).toEqual(["1", "4", "5"]);
  });

  it("ctrl+a in the filter field selects text, not songs", () => {
    const { getByLabelText, selected } = setup([track(1), track(2)]);
    const field = getByLabelText("Filter");
    field.focus();
    expect(ctrlA(field)).toBe(true);
    expect(selected()).toEqual([]);
  });

  it("ctrl+a leaves a user shortcut bound to it alone", () => {
    const store = createStore();
    store.set(shortcutsAtom, {
      ...DEFAULT_BINDINGS,
      likeToggle: { code: "KeyA", mod: true, shift: false, alt: false },
    });
    const { selected } = setup([track(1), track(2)], { store });
    expect(ctrlA()).toBe(true);
    expect(selected()).toEqual([]);
  });

  it("ctrl+a stays on the first list until a row in a later one is clicked", () => {
    // One selection per page: selecting in the later list clears the first.
    const store = createStore();
    const main = [track(1), track(2)];
    const recs = [track(3), track(4)];
    const onPlay = vi.fn();
    const page = (withRecs: boolean) => (
      <Provider store={store}>
        <TrackList tracks={main} onPlay={onPlay} />
        {withRecs && <TrackList tracks={recs} onPlay={onPlay} />}
      </Provider>
    );
    const { rerender, container, getByText } = render(page(false));
    rerender(page(true));
    const selected = () =>
      Array.from(container.querySelectorAll("[data-selected='true']")).map(
        (r) => r.textContent?.match(/Track (\d+)/)?.[1],
      );
    ctrlA();
    expect(selected()).toEqual(["1", "2"]);
    fireEvent.click(getByText("Track 3"));
    expect(onPlay).toHaveBeenCalledWith(recs[0], 0);
    ctrlA();
    expect(selected()).toEqual(["3", "4"]);
  });

  it("esc closes an open menu before clearing selection", async () => {
    const { row, selected, queryByText } = setup([track(1), track(2)]);
    fireEvent.click(row(1), { ctrlKey: true });
    fireEvent.contextMenu(row(2));
    expect(queryByText("Play next")).not.toBeNull();
    act(() => {
      esc();
    });
    expect(queryByText("Play next")).toBeNull();
    expect(selected()).toEqual(["1"]);
    act(() => {
      esc();
    });
    expect(selected()).toEqual([]);
  });

  it("ctrl click on the album link selects instead of navigating", () => {
    const { getByText, selected } = setup([track(1), track(2)]);
    fireEvent.click(getByText("Album 2"), { ctrlKey: true });
    expect(nav.navigateToAlbum).not.toHaveBeenCalled();
    expect(selected()).toEqual(["2"]);
    fireEvent.click(getByText("Album 1"), { shiftKey: true });
    expect(nav.navigateToAlbum).not.toHaveBeenCalled();
    expect(selected()).toEqual(["1", "2"]);
  });

  it("selected row shows a check instead of its number", () => {
    const { row, queryAllByLabelText } = setup([track(1), track(2)]);
    const numberCell = () => row(2).firstElementChild as HTMLElement;
    expect(numberCell().textContent).toBe("2");
    expect(queryAllByLabelText("Selected")).toHaveLength(0);
    fireEvent.click(row(2), { ctrlKey: true });
    expect(numberCell().textContent).toBe("");
    expect(
      numberCell().querySelector("[aria-label='Selected']"),
    ).not.toBeNull();
    expect(row(2).className).toContain("bg-th-accent/10");
    expect(row(2).className).toContain("select-none");
  });

  it("does nothing when selection is turned off", () => {
    const { row, onPlay, selected } = setup([track(1), track(2)], {
      selectable: false,
    });
    fireEvent.click(row(1), { ctrlKey: true });
    expect(ctrlA()).toBe(true);
    expect(selected()).toEqual([]);
    expect(onPlay).toHaveBeenCalledTimes(1);
  });
});
