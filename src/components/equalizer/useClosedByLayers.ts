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
