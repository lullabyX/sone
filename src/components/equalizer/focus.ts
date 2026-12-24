import type { KeyboardEvent, MouseEvent } from "react";
import { claimKey } from "../../lib/keyClaim";

const FIELDS = "input, textarea, select";

/** For `onMouseDown`: a click works without taking the focus, so Space still
 *  pauses the music afterwards. */
export function clickWithoutFocus(e: MouseEvent): void {
  if (e.defaultPrevented || (e.target as Element).closest(FIELDS)) return;
  e.preventDefault();
  const focused = document.activeElement;
  if (
    focused instanceof HTMLElement &&
    focused.matches(`button, [role="slider"], ${FIELDS}`)
  )
    focused.blur();
}

/** For `onKeyDown`, together with `clickWithoutFocus`: a button that has the
 *  focus was reached with the keyboard, so Space is meant for it. */
export function keepSpaceOnButtons(e: KeyboardEvent): void {
  if (e.key === " " && (e.target as Element).closest("button"))
    claimKey(e.nativeEvent);
}
