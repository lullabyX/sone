import type { Track } from "../types";

/** `ids` land as one block, in this order, directly before `before` (null = end). */
export type MoveStep = { ids: string[]; before: string | null };

export function moveBlock(
  order: string[],
  moved: Set<string>,
  before: string | null,
): string[] {
  if (before !== null && moved.has(before)) {
    throw new Error("cannot move entries before one of themselves");
  }
  const block = order.filter((id) => moved.has(id));
  const rest = order.filter((id) => !moved.has(id));
  const at = before === null ? -1 : rest.indexOf(before);
  if (at < 0) return [...rest, ...block];
  return [...rest.slice(0, at), ...block, ...rest.slice(at)];
}

/** `order` after the server applies `step`. */
export function applyStep(order: string[], step: MoveStep): string[] {
  const ids = new Set(step.ids);
  const rest = order.filter((id) => !ids.has(id));
  const at = step.before === null ? -1 : rest.indexOf(step.before);
  if (at < 0) return [...rest, ...step.ids];
  return [...rest.slice(0, at), ...step.ids, ...rest.slice(at)];
}

export function nudge(
  order: string[],
  moved: Set<string>,
  dir: -1 | 1,
): string[] {
  const src = dir === -1 ? order : [...order].reverse();
  const out: string[] = [];
  let i = 0;
  while (i < src.length) {
    const id = src[i];
    let j = i + 1;
    if (!moved.has(id)) while (j < src.length && moved.has(src[j])) j++;
    out.push(...src.slice(i + 1, j), id);
    i = j;
  }
  return dir === -1 ? out : out.reverse();
}

export function planMoves(
  from: string[],
  to: string[],
  moved: Set<string>,
): MoveStep[] {
  const pos = new Map(from.map((id, i) => [id, i]));
  const steps: MoveStep[] = [];
  let run: string[] = [];
  const close = (before: string | null) => {
    if (run.length === 0) return;
    const end = before === null ? from.length : pos.get(before)!;
    const start = end - run.length;
    const inPlace = start >= 0 && run.every((id, k) => from[start + k] === id);
    if (!inPlace) steps.push({ ids: run, before });
    run = [];
  };
  for (const id of to) {
    if (moved.has(id)) run.push(id);
    else close(id);
  }
  close(null);
  return steps;
}

export function needsEnd(steps: MoveStep[]): boolean {
  return steps.some((s) => s.before === null);
}

export const idsOf = (rows: Track[]) =>
  rows.flatMap((t) => (t.itemUuid ? [t.itemUuid] : []));

/** `rows` in `order`; rows without an entry id keep their place. */
export function arrange(rows: Track[], order: string[]): Track[] {
  const byId = new Map(rows.map((t) => [t.itemUuid, t]));
  let k = 0;
  return rows.map((t) => (t.itemUuid ? byId.get(order[k++])! : t));
}
