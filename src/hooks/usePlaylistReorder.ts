import {
  useEffect,
  useLayoutEffect,
  useMemo,
  useState,
  type MutableRefObject,
} from "react";
import type { Track } from "../types";
import {
  applyStep,
  arrange,
  idsOf,
  moveBlock,
  needsEnd,
  nudge as nudgeOrder,
  planMoves,
  type MoveStep,
} from "../lib/playlistMoves";
import { playlistRevision } from "../lib/playlistEdits";
import { useTranslation } from "react-i18next";
import i18n from "../i18n";
import { useToast } from "../contexts/ToastContext";
import { TRACK_SORT_OPTIONS } from "../components/tv/tvSort";
import { usePlaylists } from "./usePlaylists";

export interface PlaylistReorder {
  /** Own playlist, in playlist order, not filtering. */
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
  // Finished bursts not yet sent, oldest first.
  const pending: Burst[] = [];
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
    const out = pending.splice(0);
    if (burst) out.push(burst);
    burst = null;
    return out;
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
    a.showToast(i18n.t("menus:reorder.moveFailed", { count: n }), "error");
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
          latest().showToast(
            i18n.t("menus:reorder.moved", { count: n }),
            "info",
            UNDO_TOAST_MS,
            {
              label: i18n.t("menus:selection.undo"),
              onClick: () => {
                if (undone) return;
                undone = true;
                void run(() => undo(pid, n, tracks, undoSteps));
              },
            },
          );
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
    await sendAll(take());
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
    if (shown) show(pid, steps.reduce(applyStep, order));
    write(pid, n, tracks, steps, null, shown);
  };

  /** Rows past the loaded ones, with a spinner while they come in. */
  let hideLoading = () => {};
  const loadRest = async (a: Latest) => {
    const done = a.showToast(i18n.t("menus:reorder.loadingRest"), "loading");
    hideLoading = done;
    try {
      await a.loadAll();
    } finally {
      done();
      hideLoading = () => {};
    }
  };

  const sendBurst = async (b: Burst) => {
    let { from, to } = b;
    let steps = planMoves(from, to, b.moved);
    if (steps.length === 0) return;
    let back = planMoves(to, from, b.moved);
    const a = latest();
    if (a.hasMore && (needsEnd(steps) || needsEnd(back))) {
      try {
        if (a.playlistId !== b.playlistId) throw new Error("page changed");
        await loadRest(a);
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

  const sendAll = async (bursts: Burst[]) => {
    for (const b of bursts) await sendBurst(b);
  };

  /** `target` picks the entry to land before (null = end), or undefined
   *  to leave things as they are. */
  const move = (
    tracks: Track[],
    target: (rows: Track[], moved: Set<string>) => string | null | undefined,
  ) =>
    run(async () => {
      await sendAll(take());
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
          await loadRest(latest());
        } catch {
          latest().showToast(
            i18n.t("menus:reorder.moveFailed", { count: p.moved.size }),
            "error",
          );
          return;
        }
        // Nudges made while the rest loaded go out first.
        await sendAll(take());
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

  const flush = () => run(() => sendAll(take()));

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
        const done = burst;
        burst = null;
        const rows = a.rowsRevisionRef.current;
        done.shownAt =
          sameOrder(order, done.to) &&
          rows.id === done.playlistId &&
          rows.revision === playlistRevision(done.playlistId)
            ? rows
            : null;
        pending.push(done);
        void run(() => sendAll(pending.splice(0)));
      }
      burst ??= { playlistId: pid, from: order, to: order, moved, tracks };
      const next = nudgeOrder(order, moved, dir);
      burst.to = next;
      if (next.some((id, i) => id !== order[i])) show(pid, next);
      clearTimeout(timer);
      timer = setTimeout(() => void flush(), NUDGE_IDLE_MS);
    },
    flush,
    /** The rest may still load after leaving; its spinner shouldn't follow. */
    hideLoading: () => hideLoading(),
  };
}

/** Rearranging the songs of one's own playlist, on screen first. Undefined
 *  for playlists that aren't the user's own. */
export function usePlaylistReorder(
  args: UsePlaylistReorderArgs,
): PlaylistReorder | undefined {
  const { t } = useTranslation(["common", "tv", "menus"]);
  const { showToast } = useToast();
  const { movePlaylistEntries } = usePlaylists();
  const [c] = useState(createReorder);
  useLayoutEffect(() => c.sync({ ...args, showToast, movePlaylistEntries }));

  // Leaving the playlist (or the page) sends what's pending.
  useEffect(
    () => () => {
      c.hideLoading();
      void c.flush();
    },
    [c, args.playlistId],
  );

  const { isUserPlaylist, sortColumn } = args;
  const enabled = isEnabled(args);
  const sortLabelKey =
    sortColumn === null
      ? null
      : TRACK_SORT_OPTIONS.find((o) => o.value === sortColumn)?.labelKey;
  return useMemo(() => {
    if (!isUserPlaylist) return undefined;
    return {
      moveBefore: c.moveBefore,
      moveToTop: c.moveToTop,
      moveToBottom: c.moveToBottom,
      nudge: c.nudge,
      flush: c.flush,
      enabled,
      blockedReason: enabled ? null : t("menus:reorder.onlyCustomOrder"),
      sortLabel: sortLabelKey ? t(sortLabelKey) : null,
    };
  }, [c, isUserPlaylist, enabled, sortLabelKey, t]);
}
