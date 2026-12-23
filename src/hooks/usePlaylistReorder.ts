import {
  useEffect,
  useLayoutEffect,
  useMemo,
  useState,
  type MutableRefObject,
} from "react";
import type { Track } from "../types";
import {
  moveBlock,
  needsEnd,
  nudge as nudgeOrder,
  planMoves,
  type MoveStep,
} from "../lib/playlistMoves";
import { playlistRevision } from "../lib/playlistEdits";
import { useToast } from "../contexts/ToastContext";
import { TRACK_SORT_OPTIONS } from "../components/tv/tvSort";
import { usePlaylists } from "./usePlaylists";
import { songs } from "./useSelectionActions";

export interface PlaylistReorder {
  /** Own playlist, custom order, not filtering. */
  enabled: boolean;
  blockedReason: string | null;
  /** The sort column's label when sorted. */
  sortLabel: string | null;
  /** `before` null = end. */
  moveBefore(tracks: Track[], before: Track | null): Promise<void>;
  moveToTop(tracks: Track[]): Promise<void>;
  moveToBottom(tracks: Track[]): Promise<void>;
  /** Moves one place now; the write goes out after a short pause. */
  nudge(tracks: Track[], dir: -1 | 1): void;
  /** Queues a pending nudge write now. */
  flush(): Promise<void>;
}

export interface UsePlaylistReorderArgs {
  playlistId: string;
  isUserPlaylist: boolean | undefined;
  sortColumn: string | null;
  isFiltering: boolean;
  hasMore: boolean;
  /** The loaded rows, in order; kept in step with `setRows`. */
  rowsRef: MutableRefObject<Track[]>;
  setRows: (rows: Track[]) => void;
  rowsRevisionRef: MutableRefObject<{ id: string; revision: number }>;
  loadAll: () => Promise<unknown>;
  reload: () => void;
}

const NUDGE_IDLE_MS = 600;
const UNDO_TOAST_MS = 8000;

interface Latest extends UsePlaylistReorderArgs {
  showToast: ReturnType<typeof useToast>["showToast"];
  movePlaylistEntries: ReturnType<typeof usePlaylists>["movePlaylistEntries"];
}

interface Burst {
  playlistId: string;
  from: string[];
  to: string[];
  moved: Set<string>;
  tracks: Track[];
  /** Set when another selection's nudge takes over the screen before this
   *  burst is sent: the rows-revision object they were shown at (null: not
   *  shown). Shown at send time only if no reload replaced it since. */
  shownAt?: object | null;
}

const idsOf = (rows: Track[]) =>
  rows.flatMap((t) => (t.itemUuid ? [t.itemUuid] : []));

/** `rows` in `order`; rows without an entry id keep their place. */
function arrange(rows: Track[], order: string[]): Track[] {
  const byId = new Map(rows.map((t) => [t.itemUuid, t]));
  let k = 0;
  return rows.map((t) => (t.itemUuid ? byId.get(order[k++])! : t));
}

const applySteps = (order: string[], steps: MoveStep[]) =>
  steps.reduce((o, s) => moveBlock(o, new Set(s.ids), s.before), order);

const sameOrder = (a: string[], b: string[]) =>
  a.length === b.length && a.every((id, i) => id === b[i]);

const sameSet = (a: Set<string>, b: Set<string>) =>
  a.size === b.size && [...a].every((id) => b.has(id));

const isEnabled = (a: UsePlaylistReorderArgs) =>
  !!a.isUserPlaylist && a.sortColumn === null && !a.isFiltering;

function createReorder() {
  let current: Latest;
  const latest = () => current;
  let chain = Promise.resolve();
  let burst: Burst | null = null;
  let timer: ReturnType<typeof setTimeout> | undefined;

  // Moves are planned and queued one after another, in the order made.
  const run = (job: () => Promise<void>) => {
    chain = chain.then(job).catch((err) => {
      console.error("Failed to move playlist entries:", err);
    });
    return chain;
  };

  const take = () => {
    clearTimeout(timer);
    const b = burst;
    burst = null;
    return b;
  };

  const show = (pid: string, order: string[]) => {
    const a = latest();
    if (a.playlistId !== pid) return;
    a.rowsRef.current = arrange(a.rowsRef.current, order);
    a.setRows(a.rowsRef.current);
  };

  // The rows already show this write: the page needn't reload for it.
  const markOwnWrite = (pid: string) => {
    const a = latest();
    const rows = a.rowsRevisionRef.current;
    if (
      a.playlistId === pid &&
      rows.id === pid &&
      rows.revision === playlistRevision(pid)
    ) {
      a.rowsRevisionRef.current = { id: pid, revision: rows.revision + 1 };
    }
  };

  const fail = (pid: string, n: number) => {
    const a = latest();
    a.showToast(`Couldn't move ${songs(n)}`, "error");
    if (a.playlistId === pid) a.reload();
  };

  const write = (
    pid: string,
    n: number,
    tracks: Track[],
    steps: MoveStep[],
    undoSteps: MoveStep[] | null,
    shown: boolean,
  ) => {
    const byId = new Map(tracks.map((t) => [t.itemUuid, t]));
    if (shown) markOwnWrite(pid);
    latest()
      .movePlaylistEntries(
        pid,
        steps.map((s) => ({
          tracks: s.ids.map((id) => byId.get(id)!),
          before: s.before,
        })),
      )
      .then(
        () => {
          if (!undoSteps) return;
          let undone = false;
          latest().showToast(`Moved ${songs(n)}`, "info", UNDO_TOAST_MS, {
            label: "Undo",
            onClick: () => {
              if (undone) return;
              undone = true;
              void run(() => undo(pid, n, tracks, undoSteps));
            },
          });
        },
        () => fail(pid, n),
      );
  };

  const undo = async (
    pid: string,
    n: number,
    tracks: Track[],
    steps: MoveStep[],
  ) => {
    await sendBurst(take());
    const a = latest();
    const order = idsOf(a.rowsRef.current);
    const present = new Set(order);
    // Rows reloaded since may lack an entry or its anchor: the page then
    // reloads after the write rather than guessing.
    const shown =
      a.playlistId === pid &&
      a.sortColumn === null &&
      !(a.hasMore && needsEnd(steps)) &&
      steps.every(
        (s) =>
          s.ids.every((id) => present.has(id)) &&
          (s.before === null || present.has(s.before)),
      );
    if (shown) show(pid, applySteps(order, steps));
    write(pid, n, tracks, steps, null, shown);
  };

  const sendBurst = async (b: Burst | null) => {
    if (!b) return;
    let { from, to } = b;
    let steps = planMoves(from, to, b.moved);
    if (steps.length === 0) return;
    let back = planMoves(to, from, b.moved);
    const a = latest();
    if (a.hasMore && (needsEnd(steps) || needsEnd(back))) {
      try {
        if (a.playlistId !== b.playlistId) throw new Error("page changed");
        await a.loadAll();
      } catch {
        fail(b.playlistId, b.moved.size);
        return;
      }
      const known = new Set(to);
      const tail = idsOf(a.rowsRef.current).filter((id) => !known.has(id));
      from = [...from, ...tail];
      to = [...to, ...tail];
      steps = planMoves(from, to, b.moved);
      back = planMoves(to, from, b.moved);
    }
    // A reload since the nudges replaced the rows they were made on.
    const shown =
      b.shownAt === undefined
        ? sameOrder(idsOf(a.rowsRef.current), to)
        : b.shownAt === a.rowsRevisionRef.current;
    write(b.playlistId, b.moved.size, b.tracks, steps, back, shown);
  };

  /** `target` picks the entry to land before (null = end), or undefined
   *  to leave things as they are. */
  const move = (
    tracks: Track[],
    target: (rows: Track[], moved: Set<string>) => string | null | undefined,
  ) =>
    run(async () => {
      await sendBurst(take());
      const pid = latest().playlistId;
      const plan = () => {
        const a = latest();
        if (!isEnabled(a) || a.playlistId !== pid) return null;
        const from = idsOf(a.rowsRef.current);
        const present = new Set(from);
        const moved = new Set(idsOf(tracks).filter((id) => present.has(id)));
        if (moved.size === 0) return null;
        const before = target(a.rowsRef.current, moved);
        if (before === undefined) return null;
        const to = moveBlock(from, moved, before);
        const steps = planMoves(from, to, moved);
        return { to, moved, steps, back: planMoves(to, from, moved) };
      };

      let p = plan();
      if (!p) return;
      if (latest().hasMore && (needsEnd(p.steps) || needsEnd(p.back))) {
        try {
          await latest().loadAll();
        } catch {
          latest().showToast(`Couldn't move ${songs(p.moved.size)}`, "error");
          return;
        }
        // Nudges made while the rest loaded go out first.
        await sendBurst(take());
        p = plan();
        if (!p) return;
      }
      if (p.steps.length === 0) return;
      show(pid, p.to);
      write(pid, p.moved.size, tracks, p.steps, p.back, true);
    });

  const firstUnmoved = (rows: Track[], from: number, moved: Set<string>) => {
    for (let i = from; i < rows.length; i++) {
      const id = rows[i].itemUuid;
      if (id && !moved.has(id)) return id;
    }
    return null;
  };

  const flush = () => run(() => sendBurst(take()));

  return {
    sync: (next: Latest) => {
      current = next;
    },
    moveBefore: (tracks: Track[], before: Track | null) =>
      move(tracks, (rows, moved) => {
        if (!before) return null;
        const at = rows.findIndex(
          (t) =>
            t === before ||
            (!!before.itemUuid && t.itemUuid === before.itemUuid),
        );
        return at < 0 ? undefined : firstUnmoved(rows, at, moved);
      }),
    moveToTop: (tracks: Track[]) =>
      move(tracks, (rows, moved) => firstUnmoved(rows, 0, moved)),
    moveToBottom: (tracks: Track[]) => move(tracks, () => null),
    nudge: (tracks: Track[], dir: -1 | 1) => {
      const a = latest();
      if (!isEnabled(a)) return;
      const pid = a.playlistId;
      const order = idsOf(a.rowsRef.current);
      const present = new Set(order);
      const moved = new Set(idsOf(tracks).filter((id) => present.has(id)));
      if (moved.size === 0) return;
      if (burst && (burst.playlistId !== pid || !sameSet(burst.moved, moved))) {
        const done = take()!;
        const rows = a.rowsRevisionRef.current;
        done.shownAt =
          sameOrder(order, done.to) &&
          rows.id === done.playlistId &&
          rows.revision === playlistRevision(done.playlistId)
            ? rows
            : null;
        void run(() => sendBurst(done));
      }
      burst ??= { playlistId: pid, from: order, to: order, moved, tracks };
      const next = nudgeOrder(order, moved, dir);
      burst.to = next;
      if (next.some((id, i) => id !== order[i])) show(pid, next);
      clearTimeout(timer);
      timer = setTimeout(() => void flush(), NUDGE_IDLE_MS);
    },
    flush,
  };
}

/** Rearranging the songs of one's own playlist, on screen first. Undefined
 *  for playlists that aren't the user's own. */
export function usePlaylistReorder(
  args: UsePlaylistReorderArgs,
): PlaylistReorder | undefined {
  const { showToast } = useToast();
  const { movePlaylistEntries } = usePlaylists();
  const [c] = useState(createReorder);
  useLayoutEffect(() => c.sync({ ...args, showToast, movePlaylistEntries }));

  // Leaving the playlist (or the page) sends what's pending.
  useEffect(() => () => void c.flush(), [c, args.playlistId]);

  const { isUserPlaylist, sortColumn } = args;
  const enabled = isEnabled(args);
  return useMemo(() => {
    if (!isUserPlaylist) return undefined;
    return {
      moveBefore: c.moveBefore,
      moveToTop: c.moveToTop,
      moveToBottom: c.moveToBottom,
      nudge: c.nudge,
      flush: c.flush,
      enabled,
      blockedReason: enabled ? null : "Only in custom order",
      sortLabel:
        sortColumn === null
          ? null
          : (TRACK_SORT_OPTIONS.find((o) => o.value === sortColumn)?.label ??
            null),
    };
  }, [c, isUserPlaylist, enabled, sortColumn]);
}
