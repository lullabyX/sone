import { useEffect } from "react";
import { DISMISS_PRIORITY, onLayerOpen } from "../../lib/dismissStack";

/** Closes an equalizer window when a dialog or the fullscreen player opens. */
export function useClosedByLayers(onClose: () => void) {
  useEffect(
    () =>
      onLayerOpen((priority) => {
        // Dialogs opened from a menu are just above it.
        if (
          priority >= DISMISS_PRIORITY.overlay &&
          priority !== DISMISS_PRIORITY.contextMenu
        )
          onClose();
      }),
    [onClose],
  );
}

/** A click there leaves the window open. It is part of the player bar itself. */
const STAYS_OPEN = ".player-bar, .sone-toasts, [data-menu-portal]";

/** Closes the panel or the editor with a click anywhere else in the app. */
export function useClosedByClickElsewhere(onClose: () => void) {
  useEffect(() => {
    const onMouseDown = (e: MouseEvent) => {
      if (!(e.target as Element).closest(STAYS_OPEN)) onClose();
    };
    document.addEventListener("mousedown", onMouseDown);
    return () => document.removeEventListener("mousedown", onMouseDown);
  }, [onClose]);
}
