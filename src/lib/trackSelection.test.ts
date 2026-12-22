import { describe, it, expect, afterEach } from "vitest";
import { act, cleanup, render, renderHook } from "@testing-library/react";
import { createElement, type ReactNode } from "react";
import { Provider, createStore } from "jotai";
import { mkTrack } from "../components/tv/tvTestUtils";
import {
  clear,
  forget,
  isSelectable,
  rowKeys,
  selectAll,
  selectRange,
  toggle,
} from "./trackSelection";
import {
  TrackSelectionProvider,
  getActiveScope,
  useIsRowSelected,
  useTrackSelection,
  useTrackSelectionActions,
  type TrackSelectionActions,
} from "../contexts/TrackSelectionContext";

const prefs = { allowExplicit: true, allowAi: true };
const all = () => true;

afterEach(cleanup);

describe("rowKeys", () => {
  it("keys duplicate tracks distinctly", () => {
    const withUuid = [
      mkTrack(1, { itemUuid: "a" }),
      mkTrack(1, { itemUuid: "b" }),
    ];
    expect(rowKeys(withUuid)).toEqual(["a", "b"]);

    const bare = [
      mkTrack(1, { itemUuid: undefined }),
      mkTrack(2, { itemUuid: undefined }),
      mkTrack(1, { itemUuid: undefined }),
      mkTrack(1, { itemUuid: undefined }),
    ];
    expect(rowKeys(bare)).toEqual(["t1", "t2", "t1#1", "t1#2"]);
  });

  it("keys are stable when rows are appended", () => {
    const page = [1, 2, 1].map((id) => mkTrack(id, { itemUuid: undefined }));
    const more = [...page, mkTrack(3, { itemUuid: undefined }), page[0]];
    expect(rowKeys(more).slice(0, page.length)).toEqual(rowKeys(page));
    expect(rowKeys(more)).toEqual(["t1", "t2", "t1#1", "t3", "t1#2"]);
  });
});

describe("isSelectable", () => {
  it("rejects blocked and unavailable tracks, never gates videos on streams", () => {
    expect(isSelectable(mkTrack(1), prefs)).toBe(true);
    expect(
      isSelectable(mkTrack(1, { explicit: true }), {
        allowExplicit: false,
        allowAi: true,
      }),
    ).toBe(false);
    expect(isSelectable(mkTrack(1, { streamReady: false }), prefs)).toBe(false);
    expect(
      isSelectable(
        mkTrack(1, { streamReady: false, itemType: "video" }),
        prefs,
      ),
    ).toBe(true);
  });
});

describe("reducers", () => {
  const tracks = [1, 2, 3, 4, 5].map((id) => mkTrack(id));
  const keys = rowKeys(tracks);

  it("shift range replaces, ctrl-shift range adds", () => {
    let sel = toggle(clear(), keys[0], tracks[0]);
    sel = toggle(sel, keys[4], tracks[4]);
    expect(sel.anchor).toBe(keys[4]);

    sel = toggle(sel, keys[1], tracks[1]);
    const replaced = selectRange(sel, keys, tracks, keys[3], false);
    expect(replaced.order).toEqual([keys[1], keys[2], keys[3]]);
    expect(replaced.anchor).toBe(keys[1]);

    const added = selectRange(sel, keys, tracks, keys[3], true);
    expect(new Set(added.order)).toEqual(
      new Set([keys[0], keys[4], keys[1], keys[2], keys[3]]),
    );
    expect(added.anchor).toBe(keys[1]);

    const backwards = selectRange(
      toggle(clear(), keys[3], tracks[3]),
      keys,
      tracks,
      keys[1],
      false,
    );
    expect(backwards.order).toEqual([keys[1], keys[2], keys[3]]);
  });

  it("range with no anchor selects just the clicked row", () => {
    const sel = selectRange(clear(), keys, tracks, keys[2], false);
    expect(sel.order).toEqual([keys[2]]);
    expect(sel.anchor).toBe(keys[2]);
  });

  it("forget drops keys, and the anchor when it was one of them", () => {
    let sel = toggle(clear(), keys[0], tracks[0]);
    sel = toggle(sel, keys[1], tracks[1]);
    sel = toggle(sel, keys[2], tracks[2]);
    const kept = forget(sel, [keys[0], "not-selected"]);
    expect(kept.order).toEqual([keys[1], keys[2]]);
    expect([...kept.byKey.keys()]).toEqual([keys[1], keys[2]]);
    expect(kept.anchor).toBe(keys[2]);
    expect(forget(sel, [keys[2]]).anchor).toBeNull();
    expect(forget(sel, ["not-selected"])).toBe(sel);
  });

  it("toggle removes a selected row", () => {
    const sel = toggle(toggle(clear(), keys[0], tracks[0]), keys[0], tracks[0]);
    expect(sel.order).toEqual([]);
    expect(sel.byKey.size).toBe(0);
  });

  it("skips rows that cannot be selected", () => {
    const canSelect = (t: { id: number }) => t.id !== 3;
    const sel = selectRange(
      toggle(clear(), keys[0], tracks[0], canSelect),
      keys,
      tracks,
      keys[4],
      false,
      canSelect,
    );
    expect(sel.order).toEqual([keys[0], keys[1], keys[3], keys[4]]);
    expect(toggle(clear(), keys[2], tracks[2], canSelect).order).toEqual([]);
    expect(selectAll(clear(), keys, tracks, canSelect).order).toEqual([
      keys[0],
      keys[1],
      keys[3],
      keys[4],
    ]);
  });

  it("select all keeps rows already selected elsewhere", () => {
    const other = mkTrack(9);
    const sel = selectAll(toggle(clear(), "entry-9", other), keys, tracks, all);
    expect(sel.order).toEqual(["entry-9", ...keys]);
  });
});

function wrapper({ children }: { children: ReactNode }) {
  return createElement(
    Provider,
    { store: createStore() },
    createElement(TrackSelectionProvider, { scopeId: "page", children }),
  );
}

describe("TrackSelectionProvider", () => {
  it("range across two registered lists follows mount order", () => {
    const disc1 = [1, 2, 3].map((id) => mkTrack(id));
    const disc2 = [4, 5, 6].map((id) => mkTrack(id));
    const { result } = renderHook(() => useTrackSelection(), { wrapper });

    act(() => {
      result.current.registerList("disc1", () => ({
        keys: rowKeys(disc1),
        tracks: disc1,
      }));
      result.current.registerList("disc2", () => ({
        keys: rowKeys(disc2),
        tracks: disc2,
      }));
    });
    act(() => result.current.toggle("entry-2", disc1[1]));
    act(() => result.current.range("entry-5", false));

    expect(result.current.selection.order).toEqual([
      "entry-2",
      "entry-3",
      "entry-4",
      "entry-5",
    ]);
    expect(result.current.count).toBe(4);
    expect(result.current.isActive).toBe(true);
  });

  it("selectedTracks returns list order then hidden ones", () => {
    const tracks = [1, 2, 3, 4].map((id) => mkTrack(id));
    let visible = tracks;
    const { result } = renderHook(() => useTrackSelection(), { wrapper });

    act(() => {
      result.current.registerList("list", () => ({
        keys: rowKeys(visible),
        tracks: visible,
      }));
    });
    act(() => result.current.toggle("entry-4", tracks[3]));
    act(() => result.current.toggle("entry-1", tracks[0]));
    act(() => result.current.toggle("entry-3", tracks[2]));

    visible = [tracks[2], tracks[3]];
    expect(result.current.selectedTracks().map((t) => t.id)).toEqual([3, 4, 1]);
    expect(result.current.hiddenCount(new Set(rowKeys(visible)))).toBe(1);
  });

  it("selectAllLoaded skips unavailable rows and clear empties", () => {
    const tracks = [mkTrack(1), mkTrack(2, { streamReady: false }), mkTrack(3)];
    const { result } = renderHook(() => useTrackSelection(), { wrapper });
    act(() => {
      result.current.registerList("list", () => ({
        keys: rowKeys(tracks),
        tracks,
      }));
    });
    act(() => result.current.selectAllLoaded());
    expect(result.current.selection.order).toEqual(["entry-1", "entry-3"]);
    act(() => result.current.clear());
    expect(result.current.count).toBe(0);
    expect(result.current.isActive).toBe(false);
  });

  it("toggling a row re-renders only that row", () => {
    const renders: Record<string, number> = { "entry-1": 0, "entry-2": 0 };
    const counted = (key: string) => (renders[key] += 1);
    let actions: TrackSelectionActions | null = null;
    const grab = (a: TrackSelectionActions | null) => (actions = a);
    function Row({
      rowKey,
      onRender,
    }: {
      rowKey: string;
      onRender: (key: string) => void;
    }) {
      onRender(rowKey);
      return createElement("span", null, String(useIsRowSelected(rowKey)));
    }
    function Grab({ onActions }: { onActions: typeof grab }) {
      onActions(useTrackSelectionActions());
      return null;
    }
    const { container } = render(
      createElement(
        Provider,
        { store: createStore() },
        createElement(TrackSelectionProvider, {
          scopeId: "page",
          children: [
            createElement(Grab, { key: "g", onActions: grab }),
            createElement(Row, {
              key: "1",
              rowKey: "entry-1",
              onRender: counted,
            }),
            createElement(Row, {
              key: "2",
              rowKey: "entry-2",
              onRender: counted,
            }),
          ],
        }),
      ),
    );
    const before = { ...renders };
    act(() => actions!.toggle("entry-1", mkTrack(1)));
    expect(container.textContent).toBe("truefalse");
    expect(renders["entry-1"]).toBe(before["entry-1"] + 1);
    expect(renders["entry-2"]).toBe(before["entry-2"]);
  });

  it("clear forgets the anchor even when nothing is selected", () => {
    const tracks = [1, 2, 3, 4].map((id) => mkTrack(id));
    const { result } = renderHook(() => useTrackSelection(), { wrapper });
    act(() => {
      result.current.registerList("list", () => ({
        keys: rowKeys(tracks),
        tracks,
      }));
    });
    act(() => result.current.toggle("entry-1", tracks[0]));
    act(() => result.current.toggle("entry-1", tracks[0]));
    act(() => result.current.clear());
    act(() => result.current.range("entry-4", false));
    expect(result.current.selection.order).toEqual(["entry-4"]);
  });

  it("a new scope id starts with an empty selection", () => {
    const store = createStore();
    let ctx: ReturnType<typeof useTrackSelection> | null = null;
    const seen = (v: ReturnType<typeof useTrackSelection>) => (ctx = v);
    function Probe({ onValue }: { onValue: typeof seen }) {
      onValue(useTrackSelection());
      return null;
    }
    const tree = (scopeId: string) =>
      createElement(
        Provider,
        { store },
        createElement(TrackSelectionProvider, {
          scopeId,
          children: createElement(Probe, { onValue: seen }),
        }),
      );
    const { rerender } = render(tree("a"));
    act(() => ctx!.toggle("entry-1", mkTrack(1)));
    expect(ctx!.count).toBe(1);
    rerender(tree("b"));
    expect(ctx!.scopeId).toBe("b");
    expect(ctx!.count).toBe(0);
  });

  it("the same song in two lists of one scope keys apart", () => {
    const d1 = [mkTrack(7, { itemUuid: undefined })];
    const d2 = [mkTrack(7, { itemUuid: undefined })];
    const k1 = rowKeys(d1, "d1");
    const k2 = rowKeys(d2, "d2");
    expect(k1[0]).not.toBe(k2[0]);
    expect(rowKeys([mkTrack(7)], "d1")).toEqual(["entry-7"]);

    const { result } = renderHook(
      () => ({
        ctx: useTrackSelection(),
        one: useIsRowSelected(k1[0]),
        two: useIsRowSelected(k2[0]),
      }),
      { wrapper },
    );
    act(() => {
      result.current.ctx.registerList("d1", () => ({ keys: k1, tracks: d1 }));
      result.current.ctx.registerList("d2", () => ({ keys: k2, tracks: d2 }));
    });
    act(() => result.current.ctx.toggle(k1[0], d1[0]));
    expect(result.current.one).toBe(true);
    expect(result.current.two).toBe(false);
    expect(result.current.ctx.selectedTracks()).toHaveLength(1);
  });

  it("active scope stays with the first mount, follows clicks and falls back on unmount", () => {
    const store = createStore();
    const mk = (scopeId: string) =>
      function W({ children }: { children: ReactNode }) {
        return createElement(
          Provider,
          { store },
          createElement(TrackSelectionProvider, { scopeId, children }),
        );
      };
    const a = renderHook(() => useTrackSelection(), { wrapper: mk("a") });
    const b = renderHook(() => useTrackSelection(), { wrapper: mk("b") });
    expect(getActiveScope()).toBe("a");
    act(() => b.result.current.markActive());
    expect(getActiveScope()).toBe("b");
    expect(b.result.current.isActiveScope()).toBe(true);
    expect(a.result.current.isActiveScope()).toBe(false);
    b.unmount();
    expect(getActiveScope()).toBe("a");
    expect(a.result.current.isActiveScope()).toBe(true);
    a.unmount();
    expect(getActiveScope()).toBe(null);
  });

  it("selecting in a second list clears the first", () => {
    const store = createStore();
    const mk = (scopeId: string) =>
      function W({ children }: { children: ReactNode }) {
        return createElement(
          Provider,
          { store },
          createElement(TrackSelectionProvider, { scopeId, children }),
        );
      };
    const a = renderHook(() => useTrackSelection(), { wrapper: mk("a") });
    const b = renderHook(() => useTrackSelection(), { wrapper: mk("b") });
    const ta = [mkTrack(1), mkTrack(2)];
    const tb = [mkTrack(3), mkTrack(4)];
    act(() => {
      a.result.current.registerList("a", () => ({
        keys: rowKeys(ta),
        tracks: ta,
      }));
      b.result.current.registerList("b", () => ({
        keys: rowKeys(tb),
        tracks: tb,
      }));
    });

    act(() => a.result.current.toggle("entry-1", ta[0]));
    act(() => b.result.current.toggle("entry-3", tb[0]));
    expect(a.result.current.count).toBe(0);
    expect(b.result.current.count).toBe(1);

    act(() => a.result.current.range("entry-2", false));
    expect(a.result.current.count).toBe(1);
    expect(b.result.current.count).toBe(0);

    act(() => b.result.current.selectAllLoaded());
    expect(a.result.current.count).toBe(0);
    expect(b.result.current.count).toBe(2);

    a.unmount();
    b.unmount();
  });
});
