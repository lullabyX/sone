import {
  createContext,
  useContext,
  useEffect,
  useMemo,
  useState,
  type ReactNode,
} from "react";
import { atom, useAtomValue, useStore, type PrimitiveAtom } from "jotai";
import type { Track } from "../types";
import { currentTrackAtom } from "../atoms/playback";
import { isContentBlocked, readContentPrefs } from "../lib/contentFilter";
import {
  clear as clearSelection,
  isSelectable,
  selectAll,
  selectRange,
  toggle as toggleKey,
  type Selection,
} from "../lib/trackSelection";

export type ListSnapshot = { keys: string[]; tracks: Track[] };

export interface TrackSelectionActions {
  scopeId: string;
  selectionAtom: PrimitiveAtom<Selection>;
  toggle: (key: string, track: Track) => void;
  range: (toKey: string, additive: boolean) => void;
  selectAllLoaded: () => void;
  clear: () => void;
  markActive: () => void;
  isActiveScope: () => boolean;
  /** Read the snapshot through a ref and register once per listId: an
   *  unregister + register moves the list to the end of the mount order. */
  registerList: (listId: string, get: () => ListSnapshot) => () => void;
  /** Selected tracks in list order, then those no mounted list shows. */
  selectedTracks: () => Track[];
  hiddenCount: (visibleKeys: Set<string>) => number;
}

export interface TrackSelectionValue extends TrackSelectionActions {
  selection: Selection;
  count: number;
  isActive: boolean;
}

const mountedScopes: string[] = [];
let activeScope: string | null = null;

/** The scope Ctrl+A belongs to: last one clicked in, else the first mounted,
 *  so a list that mounts later on the page (recommendations) can't take it. */
export function getActiveScope(): string | null {
  return activeScope ?? mountedScopes[0] ?? null;
}

const ActionsContext = createContext<TrackSelectionActions | null>(null);

type ProviderProps = { children: ReactNode; scopeId: string };

export function TrackSelectionProvider({ children, scopeId }: ProviderProps) {
  return (
    <ScopeProvider key={scopeId} scopeId={scopeId}>
      {children}
    </ScopeProvider>
  );
}

function ScopeProvider({ children, scopeId }: ProviderProps) {
  const store = useStore();
  const [selectionAtom] = useState(() => atom<Selection>(clearSelection()));
  const [lists] = useState(
    () => new Map<string, { get: () => ListSnapshot }>(),
  );

  useEffect(() => {
    mountedScopes.push(scopeId);
    if (activeScope === null) activeScope = scopeId;
    return () => {
      mountedScopes.splice(mountedScopes.lastIndexOf(scopeId), 1);
      if (activeScope === scopeId && !mountedScopes.includes(scopeId)) {
        activeScope = null;
      }
    };
  }, [scopeId]);

  const actions = useMemo<TrackSelectionActions>(() => {
    const read = () => store.get(selectionAtom);
    const write = (next: Selection) => store.set(selectionAtom, next);
    // The playing row stays selectable like it stays clickable in TrackRow.
    const canSelect = () => {
      const prefs = readContentPrefs(store);
      const playingId = store.get(currentTrackAtom)?.id;
      return (t: Track) =>
        isSelectable(t, prefs) ||
        (t.id === playingId && !isContentBlocked(t, prefs));
    };
    const loaded = (): ListSnapshot => {
      const keys: string[] = [];
      const tracks: Track[] = [];
      for (const entry of lists.values()) {
        const snap = entry.get();
        keys.push(...snap.keys);
        tracks.push(...snap.tracks);
      }
      return { keys, tracks };
    };
    const markActive = () => {
      activeScope = scopeId;
    };

    return {
      scopeId,
      selectionAtom,
      toggle: (key, track) => {
        markActive();
        write(toggleKey(read(), key, track, canSelect()));
      },
      range: (toKey, additive) => {
        markActive();
        const { keys, tracks } = loaded();
        write(selectRange(read(), keys, tracks, toKey, additive, canSelect()));
      },
      selectAllLoaded: () => {
        const { keys, tracks } = loaded();
        write(selectAll(read(), keys, tracks, canSelect()));
      },
      clear: () => {
        const sel = read();
        if (sel.order.length > 0 || sel.anchor !== null) {
          write(clearSelection());
        }
      },
      markActive,
      isActiveScope: () => getActiveScope() === scopeId,
      registerList: (listId, get) => {
        const entry = { get };
        lists.set(listId, entry);
        return () => {
          if (lists.get(listId) === entry) lists.delete(listId);
        };
      },
      selectedTracks: () => {
        const sel = read();
        const out: Track[] = [];
        const seen = new Set<string>();
        for (const key of loaded().keys) {
          const t = sel.byKey.get(key);
          if (t && !seen.has(key)) {
            out.push(t);
            seen.add(key);
          }
        }
        for (const key of sel.order) {
          if (!seen.has(key)) out.push(sel.byKey.get(key)!);
        }
        return out;
      },
      hiddenCount: (visibleKeys) =>
        read().order.filter((k) => !visibleKeys.has(k)).length,
    };
  }, [store, selectionAtom, lists, scopeId]);

  return (
    <ActionsContext.Provider value={actions}>
      {children}
    </ActionsContext.Provider>
  );
}

/** Stable actions without subscribing to the selection (for memoised rows);
 *  null outside a provider. */
export function useTrackSelectionActions(): TrackSelectionActions | null {
  return useContext(ActionsContext);
}

export function useTrackSelection(): TrackSelectionValue {
  const actions = useContext(ActionsContext);
  if (!actions) {
    throw new Error("useTrackSelection needs a TrackSelectionProvider");
  }
  const selection = useAtomValue(actions.selectionAtom);
  const count = selection.order.length;
  return useMemo(
    () => ({ ...actions, selection, count, isActive: count > 0 }),
    [actions, selection, count],
  );
}

const notSelectedAtom = atom(false);

export function useIsRowSelected(key: string): boolean {
  const actions = useContext(ActionsContext);
  const selectedAtom = useMemo(
    () =>
      actions
        ? atom((get) => get(actions.selectionAtom).byKey.has(key))
        : notSelectedAtom,
    [actions, key],
  );
  return useAtomValue(selectedAtom);
}
