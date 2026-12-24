import type { EqWindow } from "../../atoms/equalizer";

/** As laid out in `EqPanel` and `EqEditor`, all in px. */
const EDGE = 16;
const BORDER_AND_PADDING = 17;
const PANEL = 400;
const EDITOR = 960;
/** Narrower than this, the editor's table goes below its graph. */
export const SIDE_BY_SIDE_PX = 640;
const GRAPH = 428;
const TABLE = 372;
const COLUMN_GAP = 20;
const GAP = 8;
/** The least a message needs. */
const TOAST = 220;

/** How far from the left a message may reach in a window `width` px wide
 *  without covering a control: up to the panel, or to the editor's table, as
 *  there is only text below the graph. Null if that leaves too little. */
export function toastSpace(
  eqWindow: Exclude<EqWindow, "closed">,
  width: number,
): number | null {
  let end = width - EDGE - PANEL;
  if (eqWindow === "editor") {
    const content = Math.min(EDITOR, width - 2 * EDGE) - 2 * BORDER_AND_PADDING;
    if (content < SIDE_BY_SIDE_PX) return null;
    const spare = Math.max(0, content - GRAPH - COLUMN_GAP - TABLE);
    // The graph takes 1.15 parts of what is left over.
    end = width - EDGE - BORDER_AND_PADDING - TABLE - spare / 2.15;
  }
  return end - GAP < EDGE + TOAST ? null : Math.floor(end - GAP);
}
