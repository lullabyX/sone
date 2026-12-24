import { useCallback, useEffect, useRef } from "react";

type Point = Pick<MouseEvent, "screenX" | "screenY">;

/** Whether the pointer moved to where something was entered. When something
 *  appears under a resting pointer it is entered too, and the event looks the
 *  same. */
export function usePointerMoved() {
  /** Where it was last seen moving. */
  const lastRef = useRef<Point | null>(null);
  useEffect(() => {
    const note = ({ screenX, screenY }: PointerEvent) => {
      lastRef.current = { screenX, screenY };
    };
    window.addEventListener("pointermove", note, true);
    return () => window.removeEventListener("pointermove", note, true);
  }, []);
  return useCallback(({ screenX, screenY }: Point) => {
    const last = lastRef.current;
    return (
      last !== null && (last.screenX !== screenX || last.screenY !== screenY)
    );
  }, []);
}
