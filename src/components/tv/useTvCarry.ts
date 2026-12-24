import {
  useEffect,
  useLayoutEffect,
  useState,
  type KeyboardEvent,
  type MutableRefObject,
} from "react";
import {
  ArrowDownToLine,
  ArrowUpDown,
  ArrowUpToLine,
  MoveVertical,
} from "lucide-react";
import type { Track } from "../../types";
import {
  arrange,
  idsOf,
  moveBlock,
  needsEnd,
  nudge,
  planMoves,
  type MoveStep,
} from "../../lib/playlistMoves";
import { playlistBusy, playlistRevision } from "../../lib/playlistEdits";
import { useToast } from "../../contexts/ToastContext";
import { usePlaylists } from "../../hooks/usePlaylists";
import i18n from "../../i18n";
import { mediaCommandForKey } from "./tvKeys";
import type { TvMenuItem } from "./tvMenu";

export interface TvCarryArgs {
  uuid: string;
  /** The playlist is in its own order and not filtered. */
  enabled: boolean;
  active: boolean;
  /** A new value (the rows reloaded) ends a carry. */
  rowsKey: unknown;
  latest: () => { items: Track[]; hasMore: boolean };
  reorder: (items: Track[]) => void;
  loadMore: () => Promise<void>;
  loadAll: () => Promise<void>;
  rowsRevision: MutableRefObject<number | undefined>;
  /** True, after starting a reload, when the rows no longer match the
   *  server. */
  stale: () => boolean;
  reload: () => void;
  clearSelection: () => void;
  focusRow: (index: number) => void;
}

type Carry = { ids: Set<string>; original: Track[] };

const BACK_KEYS = new Set(["Escape", "BrowserBack", "GoBack", "Backspace"]);

const firstOf = (rows: Track[], ids: Set<string>) =>
  rows.findIndex((t) => !!t.itemUuid && ids.has(t.itemUuid));

interface Live extends TvCarryArgs {
  showToast: ReturnType<typeof useToast>["showToast"];
  movePlaylistEntries: ReturnType<typeof usePlaylists>["movePlaylistEntries"];
}

function createCarry(setCarrying: (c: Carry | null) => void) {
  let current: Live;
  const live = () => current;
  let carry: Carry | null = null;
  let focusAt: number | null = null;
  let loading = 0;
  let hideLoading = () => {};

  const set = (c: Carry | null) => {
    carry = c;
    setCarrying(c);
  };

  const show = (items: Track[], order: string[], ids: Set<string>) => {
    const rows = arrange(items, order);
    if (rows.some((t, i) => t !== items[i])) live().reorder(rows);
    focusAt = firstOf(rows, ids);
  };

  const fail = (n: number) => {
    const a = live();
    a.showToast(i18n.t("menus:reorder.moveFailed", { count: n }), "error");
    a.reload();
  };

  const write = (steps: MoveStep[], n: number) => {
    const a = live();
    const byId = new Map(a.latest().items.map((t) => [t.itemUuid, t]));
    a.rowsRevision.current = playlistRevision(a.uuid) + 1;
    a.movePlaylistEntries(
      a.uuid,
      steps.map((s) => ({
        tracks: s.ids.map((id) => byId.get(id)!),
        before: s.before,
      })),
    ).then(
      () => live().showToast(i18n.t("menus:reorder.moved", { count: n })),
      () => fail(n),
    );
  };

  const pick = (items: Track[], tracks: Track[]) => {
    const want = new Set(idsOf(tracks));
    return new Set(idsOf(items).filter((id) => want.has(id)));
  };

  /** Every row loaded; false when that failed, the rows went stale or the
   *  playlist was edited meanwhile. */
  const loadRest = async (n: number, shown: boolean) => {
    if (!live().latest().hasMore) return true;
    const revision = playlistRevision(live().uuid);
    // Moves started while the rest loads share one spinner.
    if (loading++ === 0)
      hideLoading = live().showToast(
        i18n.t("menus:reorder.loadingRest"),
        "loading",
      );
    try {
      await live().loadAll();
    } finally {
      if (--loading === 0) hideLoading();
    }
    if (live().latest().hasMore) {
      if (shown) fail(n);
      else
        live().showToast(
          i18n.t("menus:reorder.moveFailed", { count: n }),
          "error",
        );
      return false;
    }
    // Another edit made meanwhile: what was planned may no longer hold.
    if (playlistRevision(live().uuid) !== revision) {
      fail(n);
      return false;
    }
    return !live().stale();
  };

  const moveTo = async (tracks: Track[], top: boolean) => {
    const a = live();
    if (!a.enabled || a.stale()) return;
    a.clearSelection();
    const n = pick(a.latest().items, tracks).size;
    if (n === 0) return;
    // The bottom is known once every row is in.
    if (!top && !(await loadRest(n, false))) return;
    const items = live().latest().items;
    const from = idsOf(items);
    const moved = pick(items, tracks);
    const before = top ? (from.find((id) => !moved.has(id)) ?? null) : null;
    const to = moveBlock(from, moved, before);
    const steps = planMoves(from, to, moved);
    if (steps.length === 0) return;
    show(items, to, moved);
    write(steps, moved.size);
  };

  const start = (tracks: Track[]) => {
    const a = live();
    if (!a.enabled || a.stale()) return;
    const items = a.latest().items;
    const from = idsOf(items);
    const ids = pick(items, tracks);
    if (ids.size === 0) return;
    // The songs gather where the first of them is.
    const first = from.findIndex((id) => ids.has(id));
    const before = from.slice(first).find((id) => !ids.has(id)) ?? null;
    set({ ids, original: items });
    show(items, moveBlock(from, ids, before), ids);
  };

  const step = (c: Carry, dir: -1 | 1) => {
    const a = live();
    const { items, hasMore } = a.latest();
    const first = firstOf(items, c.ids);
    const last = first + c.ids.size - 1;
    if (dir < 0 && first === 0) return;
    if (dir > 0 && last >= items.length - 1) {
      if (hasMore && !playlistBusy(a.uuid)) void a.loadMore();
      return;
    }
    show(items, nudge(idsOf(items), c.ids, dir), c.ids);
  };

  const drop = async (c: Carry) => {
    set(null);
    const a = live();
    a.clearSelection();
    const items = a.latest().items;
    focusAt = firstOf(items, c.ids);
    const original = idsOf(c.original);
    const known = new Set(original);
    let to = idsOf(items);
    let from = [...original, ...to.filter((id) => !known.has(id))];
    let steps = planMoves(from, to, c.ids);
    if (steps.length === 0 || a.stale()) return;
    // Dropped after the last loaded row: that is the end only once every
    // row is in.
    if (needsEnd(steps)) {
      if (!(await loadRest(c.ids.size, true))) return;
      const seen = new Set(to);
      const tail = idsOf(live().latest().items).filter((id) => !seen.has(id));
      from = [...from, ...tail];
      to = [...to, ...tail];
      steps = planMoves(from, to, c.ids);
    }
    write(steps, c.ids.size);
  };

  const cancel = () => {
    const c = carry;
    if (!c) return;
    set(null);
    const a = live();
    a.clearSelection();
    const kept = new Set(c.original);
    const rows = [
      ...c.original,
      ...a.latest().items.filter((t) => !kept.has(t)),
    ];
    a.reorder(rows);
    focusAt = firstOf(rows, c.ids);
  };

  return {
    sync: (next: Live) => {
      current = next;
    },
    moveTo,
    start,
    cancel,
    /** Ends a carry whose rows were replaced. */
    forget: () => {
      carry = null;
    },
    takeFocus: () => {
      const i = focusAt;
      focusAt = null;
      return i;
    },
    /** While carrying: ↑/↓ move the songs, A drops them, Back puts them
     *  back; other keys (but media keys) do nothing. */
    onKeyDown: (e: KeyboardEvent): boolean => {
      const c = carry;
      if (!c) return false;
      if (mediaCommandForKey(e.key, e.code)) return false;
      e.preventDefault();
      if (e.key === "ArrowUp" || e.key === "ArrowDown") {
        step(c, e.key === "ArrowUp" ? -1 : 1);
      } else if (!e.repeat && e.key === "Enter") {
        void drop(c);
      } else if (!e.repeat && BACK_KEYS.has(e.key)) {
        cancel();
      }
      return true;
    },
  };
}

/** Moving songs within one's own playlist from the TV song menus: to the
 *  top, to the bottom, or carried with the arrows to a spot. */
export function useTvCarry(args: TvCarryArgs) {
  const { showToast } = useToast();
  const { movePlaylistEntries } = usePlaylists();
  const [carrying, setCarrying] = useState<Carry | null>(null);
  const [c] = useState(() => createCarry(setCarrying));
  useLayoutEffect(() => {
    c.sync({ ...args, showToast, movePlaylistEntries });
    const i = c.takeFocus();
    if (i !== null && i >= 0) args.focusRow(i);
  });

  const [rowsKey, setRowsKey] = useState(args.rowsKey);
  if (rowsKey !== args.rowsKey) {
    setRowsKey(args.rowsKey);
    setCarrying(null);
    c.forget();
  }

  const { active } = args;
  useEffect(() => {
    if (!active) c.cancel();
  }, [active, c]);

  const moveItem = (tracks: Track[]): TvMenuItem =>
    args.enabled
      ? {
          label: i18n.t("menus:reorder.move"),
          icon: ArrowUpDown,
          submenu: () => ({
            title: i18n.t("menus:reorder.move"),
            subtitle:
              tracks.length === 1
                ? tracks[0].title
                : i18n.t("menus:selection.menuTitle", { count: tracks.length }),
            items: [
              {
                label: i18n.t("menus:reorder.moveToTop"),
                icon: ArrowUpToLine,
                onSelect: () => c.moveTo(tracks, true),
              },
              {
                label: i18n.t("tv:carry.moveToSpot"),
                icon: MoveVertical,
                onSelect: () => c.start(tracks),
              },
              {
                label: i18n.t("menus:reorder.moveToBottom"),
                icon: ArrowDownToLine,
                onSelect: () => c.moveTo(tracks, false),
              },
            ],
          }),
        }
      : {
          label: i18n.t("menus:reorder.move"),
          icon: ArrowUpDown,
          detail: i18n.t("menus:reorder.onlyCustomOrder"),
          disabled: true,
        };

  return {
    /** The entry ids being carried. */
    carried: carrying?.ids ?? null,
    moveItem,
    onKeyDown: c.onKeyDown,
  };
}
