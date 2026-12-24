import {
  useEffect,
  useLayoutEffect,
  useRef,
  type KeyboardEvent,
  type MouseEvent,
  type RefObject,
} from "react";
import { claimKey } from "../../lib/keyClaim";

let isByKeyboard = false;
window.addEventListener("pointerdown", () => (isByKeyboard = false), true);
window.addEventListener(
  "keydown",
  (e) => {
    if (e.key === "Tab") isByKeyboard = true;
  },
  true,
);
window.addEventListener(
  "click",
  (e) => {
    // Without a mouse, `detail` is 0. Enter in a field also clicks "Save", but
    // that button doesn't have the focus.
    if (e.detail > 0) isByKeyboard = false;
    else if (e.target === document.activeElement) isByKeyboard = true;
  },
  true,
);

/** The keyboard is used to move around. Only then may the focus be moved by
 *  script: on a button it takes Space away from the music. */
export const isFocusByKeyboard = () => isByKeyboard;

const isField = (el: Element) => /^(INPUT|TEXTAREA|SELECT)$/.test(el.tagName);

/** For `onMouseDown`: a click works without taking the focus, so Space still
 *  pauses the music afterwards. */
export function clickWithoutFocus(e: MouseEvent): void {
  if (e.defaultPrevented || isField(e.target as Element)) return;
  e.preventDefault();
  const focused = document.activeElement;
  if (
    focused instanceof HTMLElement &&
    (focused.matches("button, [role=slider]") || isField(focused))
  )
    focused.blur();
}

/** For `onKeyDown`, together with `clickWithoutFocus`: a button that has the
 *  focus was reached with the keyboard, so Space is meant for it. */
export function keepSpaceOnButtons(e: KeyboardEvent): void {
  if (e.key === " " && (e.target as Element).closest("button"))
    claimKey(e.nativeEvent);
}

/** For a button that opens something in its place: gives it the focus back
 *  afterwards, as `isFocusByKeyboard` allows, unless another form has it. */
export function useFocusBack(isOpen: boolean) {
  const ref = useRef<HTMLButtonElement>(null);
  const wasOpenRef = useRef(isOpen);
  useEffect(() => {
    const isTaken = document.activeElement?.closest("form");
    if (wasOpenRef.current && !isOpen && !isTaken && isFocusByKeyboard())
      ref.current?.focus();
    wasOpenRef.current = isOpen;
  }, [isOpen]);
  return ref;
}

/** For a window: what had the focus can go away with its state. The focus then
 *  goes to the first match of `next`, or to the window. With `hadFocus` it does
 *  so at once, for one that takes the place of another. */
export function useKeptFocus(
  windowRef: RefObject<HTMLElement | null>,
  next?: () => string,
  hadFocus = false,
) {
  const hasFocusRef = useRef(hadFocus);
  useLayoutEffect(() => {
    if (
      !hasFocusRef.current ||
      document.activeElement !== document.body ||
      !isFocusByKeyboard()
    )
      return;
    const el = windowRef.current;
    const found = next && el?.querySelector<HTMLElement>(next());
    (found ?? el)?.focus({ preventScroll: true });
  });
  return {
    onFocus: () => void (hasFocusRef.current = true),
    onBlur: () => void (hasFocusRef.current = false),
  };
}
