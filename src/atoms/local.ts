import { atom } from "jotai";
import type { LocalSort } from "../lib/localTracks";
import type { LocalLibrary, LocalScanProgress } from "../types";

/** `null` until the first load. */
export const localLibraryAtom = atom<LocalLibrary | null>(null);

/** The first load failed. Setting it back to false loads again. */
export const localLoadFailedAtom = atom(false);

export const localScanProgressAtom = atom<LocalScanProgress | null>(null);

/** Progress counts too: a library loaded just before a scan says it isn't scanning. */
export const localScanningAtom = atom(
  (get) =>
    get(localScanProgressAtom) !== null ||
    (get(localLibraryAtom)?.scanning ?? false),
);

/** "failed" lasts for the session: files are left that can be deleted again. */
export const localDeletionAtom = atom<"running" | "failed" | null>(null);

export const DEFAULT_LOCAL_SORT: LocalSort = {
  column: "ARTIST",
  direction: "ASC",
};

/** Lasts until SONE closes, so leaving the page doesn't undo it. */
export const localSortAtom = atom<LocalSort>(DEFAULT_LOCAL_SORT);
