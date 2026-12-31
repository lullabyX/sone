import { useEffect } from "react";
import { useAtomValue, useStore } from "jotai";
import { listen } from "@tauri-apps/api/event";
import { getLocalLibrary, scanLocalLibrary } from "../api/local";
import { isAuthenticatedAtom } from "../atoms/auth";
import {
  localLibraryAtom,
  localLoadFailedAtom,
  localScanProgressAtom,
} from "../atoms/local";
import { followLocalLibrary } from "../lib/localPlayback";
import type { LocalScanProgress } from "../types";

/** Keeps the local library's atoms up to date while signed in. */
export function useLocalLibrary() {
  const store = useStore();
  const isAuthenticated = useAtomValue(isAuthenticatedAtom);

  useEffect(() => {
    if (!isAuthenticated) return;
    let active = true;
    let loading = false;
    let outdated = false;
    let progressed = false;

    const load = async () => {
      outdated = true;
      if (loading) return;
      loading = true;
      while (active && outdated) {
        outdated = false;
        progressed = false;
        let scanning = false;
        try {
          const library = await getLocalLibrary();
          if (!active) return;
          store.set(localLibraryAtom, library);
          store.set(localLoadFailedAtom, false);
          scanning = library.scanning;
          await followLocalLibrary(store, library);
          if (!active) return;
        } catch (err) {
          console.error("Failed to load the local library:", err);
          if (!active) return;
          const kept = store.get(localLibraryAtom);
          if (!kept) store.set(localLoadFailedAtom, true);
          // This may have been the scan's last event.
          else if (kept.scanning) {
            store.set(localLibraryAtom, { ...kept, scanning: false });
          }
        }
        if (scanning) continue;
        // Progress during the load: a scan started after this answer was made.
        if (progressed) outdated = true;
        else store.set(localScanProgressAtom, null);
      }
      loading = false;
    };

    const listeners = [
      listen("local-library-changed", () => {
        if (active) void load();
      }),
      listen<LocalScanProgress>("local-scan-progress", ({ payload }) => {
        if (!active) return;
        progressed = true;
        store.set(localScanProgressAtom, payload);
      }),
    ];

    const stopRetries = store.sub(localLoadFailedAtom, () => {
      const failed = store.get(localLoadFailedAtom);
      if (!failed && !store.get(localLibraryAtom)) void load();
    });

    const start = async () => {
      // Before the scan, whose events must not be missed.
      await Promise.all(listeners);
      if (active) await load();
      if (active) await scanLocalLibrary();
    };
    start().catch((err) =>
      console.error("Failed to start the local library:", err),
    );

    return () => {
      active = false;
      stopRetries();
      for (const listener of listeners) void listener.then((stop) => stop());
      store.set(localLibraryAtom, null);
      store.set(localLoadFailedAtom, false);
      store.set(localScanProgressAtom, null);
    };
  }, [isAuthenticated, store]);
}
