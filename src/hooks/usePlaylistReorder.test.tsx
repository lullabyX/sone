import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, renderHook } from "@testing-library/react";
import { Provider, createStore } from "jotai";
import type { ReactNode } from "react";
import { queueAtom } from "../atoms/playback";
import {
  __resetPlaylistEditsForTests,
  markPlaylistChanged,
  playlistRevision,
} from "../lib/playlistEdits";
import { deferred, mkTrack } from "../components/tv/tvTestUtils";
import type { Track } from "../types";

const move = vi.hoisted(() => vi.fn());
const showToast = vi.hoisted(() => vi.fn());
const dismissLoading = vi.hoisted(() => vi.fn());

vi.mock("./usePlaylists", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./usePlaylists")>()),
  usePlaylists: () => ({ movePlaylistEntries: move }),
}));
vi.mock("../contexts/ToastContext", () => ({
  useToast: () => ({ showToast }),
}));

import {
  usePlaylistReorder,
  type UsePlaylistReorderArgs,
} from "./usePlaylistReorder";

const entry = (id: string, trackId = id.charCodeAt(0)): Track =>
  mkTrack(trackId, { itemUuid: id, title: id });

const ids = (rows: Track[]) => rows.map((t) => t.itemUuid);

/** Steps as sent: entry ids per step. */
const sent = () =>
  move.mock.calls.map(([pid, steps]) => [
    pid,
    (steps as { tracks: Track[]; before: string | null }[]).map((s) => ({
      ids: ids(s.tracks),
      before: s.before,
    })),
  ]);

function setup(
  rows: Track[],
  over: Partial<UsePlaylistReorderArgs> = {},
  store = createStore(),
) {
  const rowsRef = { current: rows };
  const rowsRevisionRef = { current: { id: "p", revision: 0 } };
  const setRows = vi.fn();
  const args: UsePlaylistReorderArgs = {
    playlistId: "p",
    isUserPlaylist: true,
    sortColumn: null,
    isFiltering: false,
    hasMore: false,
    rowsRef,
    setRows,
    rowsRevisionRef,
    loadAll: vi.fn(async () => rowsRef.current),
    reload: vi.fn(),
    ...over,
  };
  const wrapper = ({ children }: { children: ReactNode }) => (
    <Provider store={store}>{children}</Provider>
  );
  const hook = renderHook(
    (p: UsePlaylistReorderArgs) => usePlaylistReorder(p),
    {
      initialProps: args,
      wrapper,
    },
  );
  const reorder = () => hook.result.current!;
  const order = () => ids(rowsRef.current);
  return { ...hook, args, rowsRef, rowsRevisionRef, setRows, reorder, order };
}

const lastToast = () => showToast.mock.lastCall!;

const five = () => ["a", "b", "c", "d", "e"].map((id) => entry(id));

beforeEach(() => {
  move.mockReset();
  move.mockResolvedValue(undefined);
  showToast.mockReset();
  dismissLoading.mockReset();
  showToast.mockReturnValue(dismissLoading);
  __resetPlaylistEditsForTests();
});

afterEach(() => {
  vi.useRealTimers();
});

describe("usePlaylistReorder", () => {
  it("moves to the top, toasts with Undo, and Undo puts the songs back", async () => {
    const rows = five();
    const { reorder, order } = setup(rows);

    await act(() => reorder().moveToTop([rows[2], rows[4]]));

    expect(order()).toEqual(["c", "e", "a", "b", "d"]);
    expect(sent()).toEqual([["p", [{ ids: ["c", "e"], before: "a" }]]]);
    const [message, type, , action] = lastToast();
    expect(message).toBe("Moved 2 songs");
    expect(type).not.toBe("error");
    expect(action.label).toBe("Undo");

    await act(async () => {
      action.onClick();
      action.onClick();
    });

    expect(order()).toEqual(["a", "b", "c", "d", "e"]);
    expect(sent()).toHaveLength(2);
    expect(sent()[1]).toEqual([
      "p",
      [
        { ids: ["c"], before: "d" },
        { ids: ["e"], before: null },
      ],
    ]);
  });

  it("undo after nudging some of the moved songs puts them back in the server's order", async () => {
    vi.useFakeTimers();
    const rows = five().slice(0, 4);
    const { reorder, order } = setup(rows);

    await act(() => reorder().moveToBottom([rows[0], rows[1]]));
    expect(order()).toEqual(["c", "d", "a", "b"]);
    const undo = lastToast()[3];

    act(() => reorder().nudge([rows[1]], -1));
    expect(order()).toEqual(["c", "d", "b", "a"]);
    await act(async () => undo.onClick());

    expect(sent()[2]).toEqual(["p", [{ ids: ["a", "b"], before: "c" }]]);
    expect(order()).toEqual(["a", "b", "c", "d"]);
  });

  it("moves only the chosen copy of a song that is in the playlist twice", async () => {
    const rows = [entry("a"), entry("x1", 7), entry("b"), entry("x2", 7)];
    const { reorder, order } = setup(rows);

    await act(() => reorder().moveToTop([rows[3]]));

    expect(order()).toEqual(["x2", "a", "x1", "b"]);
    expect(sent()).toEqual([["p", [{ ids: ["x2"], before: "a" }]]]);
  });

  it("loads the rest of the playlist before moving to the bottom", async () => {
    const rows = five().slice(0, 3);
    const loaded = deferred<Track[]>();
    const { reorder, order, rowsRef, setRows, args } = setup(rows, {
      hasMore: true,
    });
    vi.mocked(args.loadAll).mockImplementation(async () => {
      await loaded.promise;
      rowsRef.current = [...rowsRef.current, entry("d"), entry("e")];
      return rowsRef.current;
    });

    let done!: Promise<void>;
    act(() => {
      done = reorder().moveToBottom([rows[0]]);
    });
    await act(async () => {});
    expect(args.loadAll).toHaveBeenCalledTimes(1);
    expect(setRows).not.toHaveBeenCalled();
    expect(move).not.toHaveBeenCalled();
    expect(showToast).toHaveBeenCalledWith(
      "Loading the rest of the playlist…",
      "loading",
    );
    expect(dismissLoading).not.toHaveBeenCalled();

    await act(async () => {
      loaded.resolve([]);
      await done;
    });
    expect(dismissLoading).toHaveBeenCalledTimes(1);
    expect(order()).toEqual(["b", "c", "d", "e", "a"]);
    expect(sent()).toEqual([["p", [{ ids: ["a"], before: null }]]]);
  });

  it("hides the loading spinner when leaving the playlist", async () => {
    const rows = five().slice(0, 3);
    const loaded = deferred<Track[]>();
    const { reorder, args, unmount } = setup(rows, { hasMore: true });
    vi.mocked(args.loadAll).mockImplementation(() => loaded.promise);

    act(() => {
      void reorder().moveToBottom([rows[0]]);
    });
    await act(async () => {});
    expect(dismissLoading).not.toHaveBeenCalled();

    unmount();
    expect(dismissLoading).toHaveBeenCalled();
    await act(async () => loaded.resolve([]));
  });

  it("loads the rest before moving the last loaded row up, since its undo needs the end", async () => {
    const rows = five().slice(0, 3);
    const { reorder, order, rowsRef, args } = setup(rows, { hasMore: true });
    vi.mocked(args.loadAll).mockImplementation(async () => {
      rowsRef.current = [...rowsRef.current, entry("d"), entry("e")];
      return rowsRef.current;
    });

    await act(() => reorder().moveBefore([rows[2]], rows[0]));

    expect(args.loadAll).toHaveBeenCalledTimes(1);
    expect(order()).toEqual(["c", "a", "b", "d", "e"]);
    expect(sent()).toEqual([["p", [{ ids: ["c"], before: "a" }]]]);

    await act(async () => lastToast()[3].onClick());
    expect(order()).toEqual(["a", "b", "c", "d", "e"]);
    expect(sent()[1]).toEqual(["p", [{ ids: ["c"], before: "d" }]]);
  });

  it("does not move when the rest of the playlist fails to load", async () => {
    const rows = five().slice(0, 3);
    const { reorder, order, setRows, args } = setup(rows, { hasMore: true });
    vi.mocked(args.loadAll).mockRejectedValue(new Error("offline"));

    await act(() => reorder().moveToBottom([rows[0], rows[1]]));

    expect(order()).toEqual(["a", "b", "c"]);
    expect(setRows).not.toHaveBeenCalled();
    expect(move).not.toHaveBeenCalled();
    expect(lastToast().slice(0, 2)).toEqual(["Couldn't move 2 songs", "error"]);
  });

  it("moving before a row that is itself moving lands before the next unmoved row", async () => {
    const rows = five();
    const { reorder, order } = setup(rows);

    await act(() => reorder().moveBefore([rows[0], rows[3]], rows[3]));

    expect(order()).toEqual(["b", "c", "a", "d", "e"]);
    expect(sent()).toEqual([["p", [{ ids: ["a", "d"], before: "e" }]]]);
  });

  it("batches rapid nudges into one write after 600 ms", async () => {
    vi.useFakeTimers();
    const rows = five();
    const { reorder, order, setRows, rowsRevisionRef } = setup(rows);

    act(() => reorder().nudge([rows[4]], -1));
    act(() => reorder().nudge([rows[4]], -1));
    act(() => reorder().nudge([rows[4]], -1));

    expect(setRows).toHaveBeenCalledTimes(3);
    expect(order()).toEqual(["a", "e", "b", "c", "d"]);
    await act(() => vi.advanceTimersByTimeAsync(599));
    expect(move).not.toHaveBeenCalled();

    await act(() => vi.advanceTimersByTimeAsync(1));
    expect(sent()).toEqual([["p", [{ ids: ["e"], before: "b" }]]]);
    expect(lastToast()[0]).toBe("Moved 1 song");
    expect(rowsRevisionRef.current).toEqual({ id: "p", revision: 1 });
  });

  it("a reload between the nudges and their write leaves the page to reload again", async () => {
    vi.useFakeTimers();
    const rows = five();
    const { reorder, order, rowsRef, rowsRevisionRef } = setup(rows);

    act(() => reorder().nudge([rows[4]], -1));
    // A write made elsewhere reloaded the rows in the server's order.
    markPlaylistChanged("p");
    rowsRef.current = five();
    rowsRevisionRef.current = { id: "p", revision: playlistRevision("p") };
    await act(() => vi.advanceTimersByTimeAsync(600));

    expect(sent()).toEqual([["p", [{ ids: ["e"], before: "d" }]]]);
    expect(order()).toEqual(["a", "b", "c", "d", "e"]);
    expect(rowsRevisionRef.current).toEqual({ id: "p", revision: 1 });
  });

  it("nudging another selection mid-burst keeps both on screen without a reload", async () => {
    vi.useFakeTimers();
    // Queuing a write bumps the playlist's revision at once.
    move.mockImplementation(async (pid: string) => markPlaylistChanged(pid));
    const rows = five();
    const { reorder, order, rowsRevisionRef, args } = setup(rows);

    act(() => reorder().nudge([rows[4]], -1));
    act(() => reorder().nudge([rows[0]], 1));
    await act(() => vi.advanceTimersByTimeAsync(0));

    expect(sent()).toEqual([["p", [{ ids: ["e"], before: "d" }]]]);
    expect(rowsRevisionRef.current.revision).toBe(playlistRevision("p"));
    expect(order()).toEqual(["b", "a", "c", "e", "d"]);

    await act(() => vi.advanceTimersByTimeAsync(600));
    expect(sent()[1]).toEqual(["p", [{ ids: ["a"], before: "c" }]]);
    expect(rowsRevisionRef.current.revision).toBe(playlistRevision("p"));
    expect(order()).toEqual(["b", "a", "c", "e", "d"]);
    expect(args.reload).not.toHaveBeenCalled();
  });

  it("nudges made while a move waits for the rest go out in the order made", async () => {
    vi.useFakeTimers();
    const rows = five().slice(0, 4);
    const loaded = deferred<void>();
    const hook = setup(rows, { hasMore: true });
    const { reorder, order, args } = hook;
    vi.mocked(args.loadAll).mockImplementation(async () => {
      await loaded.promise;
    });

    let done!: Promise<void>;
    act(() => {
      done = reorder().moveToBottom([rows[0]]);
    });
    await act(async () => {});
    expect(args.loadAll).toHaveBeenCalledTimes(1);

    act(() => reorder().nudge([rows[1]], -1));
    act(() => reorder().nudge([rows[3]], -1));
    expect(order()).toEqual(["b", "a", "d", "c"]);

    hook.rerender({ ...args, hasMore: false });
    await act(async () => {
      loaded.resolve();
      await done;
    });
    await act(() => vi.advanceTimersByTimeAsync(1000));

    expect(order()).toEqual(["b", "d", "c", "a"]);
    expect(sent()).toEqual([
      ["p", [{ ids: ["b"], before: "a" }]],
      ["p", [{ ids: ["d"], before: "c" }]],
      ["p", [{ ids: ["a"], before: null }]],
    ]);
  });

  it("a reload between switching selection and the first write leaves the page to reload", async () => {
    vi.useFakeTimers();
    move.mockImplementation(async (pid: string) => markPlaylistChanged(pid));
    const rows = five();
    const { reorder, rowsRef, rowsRevisionRef } = setup(rows);

    let reloaded!: { id: string; revision: number };
    act(() => {
      reorder().nudge([rows[4]], -1);
      reorder().nudge([rows[0]], 1);
      // A reload lands before the first burst goes out.
      rowsRef.current = five();
      reloaded = { id: "p", revision: playlistRevision("p") };
      rowsRevisionRef.current = reloaded;
    });
    await act(() => vi.advanceTimersByTimeAsync(0));

    expect(sent()).toEqual([["p", [{ ids: ["e"], before: "d" }]]]);
    expect(rowsRevisionRef.current).toBe(reloaded);
    expect(reloaded.revision).not.toBe(playlistRevision("p"));
  });

  it("undo after a reload that loaded only part of the playlist leaves the rows to a reload", async () => {
    const rows = five().slice(0, 3);
    const hook = setup(rows, { hasMore: true });
    const { reorder, order, rowsRef, rowsRevisionRef, setRows, args } = hook;
    vi.mocked(args.loadAll).mockImplementation(async () => {
      rowsRef.current = [...rowsRef.current, entry("d"), entry("e")];
      return rowsRef.current;
    });
    await act(() => reorder().moveBefore([rows[2]], rows[0]));
    const undo = lastToast()[3];

    // The page reloaded its first page only.
    rowsRef.current = [rows[2], rows[0], rows[1]];
    rowsRevisionRef.current = { id: "p", revision: 5 };
    hook.rerender({ ...args, hasMore: true });
    setRows.mockClear();
    await act(async () => undo.onClick());

    expect(sent()[1]).toEqual(["p", [{ ids: ["c"], before: "d" }]]);
    expect(order()).toEqual(["c", "a", "b"]);
    expect(setRows).not.toHaveBeenCalled();
    expect(rowsRevisionRef.current).toEqual({ id: "p", revision: 5 });
  });

  it("undo that would need the end while more is to load leaves the rows to a reload", async () => {
    const rows = five();
    const hook = setup(rows);
    const { reorder, order, rowsRef, rowsRevisionRef, setRows, args } = hook;
    await act(() => reorder().moveToTop([rows[4]]));
    const undo = lastToast()[3];

    rowsRef.current = [rows[4], rows[0], rows[1]];
    rowsRevisionRef.current = { id: "p", revision: 5 };
    hook.rerender({ ...args, hasMore: true });
    setRows.mockClear();
    await act(async () => undo.onClick());

    expect(sent()[1]).toEqual(["p", [{ ids: ["e"], before: null }]]);
    expect(order()).toEqual(["e", "a", "b"]);
    expect(setRows).not.toHaveBeenCalled();
    expect(rowsRevisionRef.current).toEqual({ id: "p", revision: 5 });
  });

  it("sends a pending nudge before a move made right after it", async () => {
    vi.useFakeTimers();
    const rows = five();
    const { reorder, order } = setup(rows);

    act(() => reorder().nudge([rows[2]], -1));
    await act(() => vi.advanceTimersByTimeAsync(100));
    await act(() => reorder().moveToTop([rows[4]]));

    expect(order()).toEqual(["e", "a", "c", "b", "d"]);
    expect(sent()).toEqual([
      ["p", [{ ids: ["c"], before: "b" }]],
      ["p", [{ ids: ["e"], before: "a" }]],
    ]);
    await act(() => vi.advanceTimersByTimeAsync(1000));
    expect(move).toHaveBeenCalledTimes(2);
  });

  it("flush sends a pending nudge now", async () => {
    vi.useFakeTimers();
    const rows = five();
    const { reorder } = setup(rows);

    act(() => reorder().nudge([rows[1]], 1));
    await act(() => reorder().flush());

    expect(sent()).toEqual([["p", [{ ids: ["b"], before: "d" }]]]);
  });

  it("sends a pending nudge when the page goes away", async () => {
    vi.useFakeTimers();
    const rows = five();
    const { reorder, unmount } = setup(rows);

    act(() => reorder().nudge([rows[1]], 1));
    unmount();
    await act(() => vi.advanceTimersByTimeAsync(0));

    expect(sent()).toEqual([["p", [{ ids: ["b"], before: "d" }]]]);
  });

  it("a failed move shows an error and reloads", async () => {
    const rows = five();
    const { reorder, args } = setup(rows);
    move.mockRejectedValue(new Error("nope"));

    await act(() => reorder().moveToTop([rows[2], rows[3]]));

    expect(lastToast().slice(0, 2)).toEqual(["Couldn't move 2 songs", "error"]);
    expect(args.reload).toHaveBeenCalledTimes(1);
  });

  it("a failed undo shows an error and reloads", async () => {
    const rows = five();
    const { reorder, args } = setup(rows);
    await act(() => reorder().moveToTop([rows[2]]));
    move.mockRejectedValue(new Error("nope"));

    await act(async () => lastToast()[3].onClick());

    expect(lastToast().slice(0, 2)).toEqual(["Couldn't move 1 song", "error"]);
    expect(args.reload).toHaveBeenCalledTimes(1);
  });

  it("marks its own write so the page doesn't reload for it", async () => {
    const rows = five();
    const { reorder, rowsRevisionRef } = setup(rows);

    await act(() => reorder().moveToTop([rows[1]]));

    expect(rowsRevisionRef.current).toEqual({ id: "p", revision: 1 });
  });

  it("is blocked outside the playlist order, and absent on someone else's playlist", () => {
    const sorted = setup(five(), { sortColumn: "ARTIST" });
    expect(sorted.reorder().enabled).toBe(false);
    expect(sorted.reorder().blockedReason).toBe("Only in playlist order");
    expect(sorted.reorder().sortLabel).toBe("Artist");

    const filtering = setup(five(), { isFiltering: true });
    expect(filtering.reorder().enabled).toBe(false);
    expect(filtering.reorder().blockedReason).toBe("Only in playlist order");
    expect(filtering.reorder().sortLabel).toBeNull();

    const custom = setup(five());
    expect(custom.reorder().enabled).toBe(true);
    expect(custom.reorder().blockedReason).toBeNull();

    const theirs = setup(five(), { isUserPlaylist: false });
    expect(theirs.result.current).toBeUndefined();
  });

  it("does nothing while blocked", async () => {
    const rows = five();
    const { reorder, order } = setup(rows, { sortColumn: "NAME" });

    await act(() => reorder().moveToTop([rows[4]]));
    act(() => reorder().nudge([rows[4]], -1));

    expect(order()).toEqual(["a", "b", "c", "d", "e"]);
    expect(move).not.toHaveBeenCalled();
  });

  it("leaves the play queue alone", async () => {
    const store = createStore();
    const queue = [mkTrack(1), mkTrack(2)];
    store.set(queueAtom, queue);
    const rows = five();
    const { reorder } = setup(rows, {}, store);

    await act(() => reorder().moveToBottom([rows[0]]));

    expect(store.get(queueAtom)).toBe(queue);
  });
});
