import {
  createContext,
  useContext,
  useEffect,
  useMemo,
  useState,
  type ReactNode,
} from "react";
import {
  atom,
  useAtomValue,
  useStore,
  type Atom,
  type PrimitiveAtom,
} from "jotai";
import type { Track } from "../types";
import { currentTrackAtom } from "../atoms/playback";
import { isContentBlocked, readContentPrefs } from "../lib/contentFilter";
import {
  clear as clearSelection,
  forget as forgetKeys,
  isSelectable,
  selectAll,
  selectRange,
  toggle as toggleKey,
  type Selection,
} from "../lib/trackSelection";
import SelectionPill from "../components/SelectionPill";

export type ListSnapshot = {
  keys: string[];
  tracks: Track[];
  /** A text filter hides some of the list's rows. */
  filtered?: boolean;
};

/** What the scope's bulk actions act on (the pill, the "N songs" menu). */
export interface SelectionScopeOptions {
  playlistId?: string;
  playlistName?: string;
  isUserPlaylist?: boolean;
  /** Original playlist positions of `tracks`, read before `onRemoved`. */
  indicesFor?: (tracks: Track[]) => (number | undefined)[];
  /** Optimistically drop these entries from the list. */
  onRemoved?: (tracks: Track[]) => void;
  /** Reload the list from the server (after Undo or a failed remove). */
  onRestored?: () => void;
}

export interface TrackSelectionActions {
  scopeId: string;
  selectionAtom: PrimitiveAtom<Selection>;
  toggle: (key: string, track: Track) => void;
  range: (toKey: string, additive: boolean) => void;
  /** Selects every selectable row of `snapshot`, else of every mounted list. */
  selectAllLoaded: (snapshot?: ListSnapshot) => void;
  /** Whether something is selected and every selectable row of `snapshot`
   *  (else of every mounted list) is. */
  allSelected: (snapshot?: ListSnapshot) => boolean;
  clear: () => void;
  /** Deselects songs that left the list (removed, unloved). */
  forget: (keys: string[]) => void;
  markActive: () => void;
  isActiveScope: () => boolean;
  /** Read the snapshot through a ref and register once per listId: an
   *  unregister + register moves the list to the end of the mount order. */
  registerList: (listId: string, get: () => ListSnapshot) => () => void;
  /** Call after a list's snapshot changed (filter, sort, new page). */
  listsChanged: () => void;
  /** Bumped by registerList, its unregister and listsChanged. */
  listsAtom: Atom<number>;
  /** Selected tracks in list order, then those no mounted list shows. */
  selectedTracks: () => Track[];
  /** Selected keys outside `visibleKeys`; defaults to every registered list's keys. */
  hiddenCount: (visibleKeys?: Set<string>) => number;
  /** Whether a text filter hides rows of a registered list. */
  isFiltered: () => boolean;
}

export interface TrackSelectionValue extends TrackSelectionActions {
  selection: Selection;
  count: number;
  isActive: boolean;
}

const mountedScopes: string[] = [];
/** One selection at a time: a scope that gains one clears the others. */
const liveScopes = new Set<{ clear: () => void }>();
let activeScope: string | null = null;

/** The scope Ctrl+A belongs to: last one clicked in, else the first mounted,
 *  so a list that mounts later on the page (recommendations) can't take it. */
export function getActiveScope(): string | null {
  return activeScope ?? mountedScopes[0] ?? null;
}

const ActionsContext = createContext<TrackSelectionActions | null>(null);
const OptionsContext = createContext<SelectionScopeOptions>({});

type ProviderProps = {
  children: ReactNode;
  scopeId: string;
  options?: SelectionScopeOptions;
};

/** Also renders the scope's selection pill into the page's overlay slot. */
export function TrackSelectionProvider({
  children,
  scopeId,
  options,
}: ProviderProps) {
  return (
    <ScopeProvider key={scopeId} scopeId={scopeId}>
      <OptionsContext.Provider value={options ?? noOptions}>
        {children}
        <SelectionPill />
      </OptionsContext.Provider>
    </ScopeProvider>
  );
}

const noOptions: SelectionScopeOptions = {};

export function useSelectionScopeOptions(): SelectionScopeOptions {
  return useContext(OptionsContext);
}

function ScopeProvider({
  children,
  scopeId,
}: {
  children: ReactNode;
  scopeId: string;
}) {
  const store = useStore();
  const [selectionAtom] = useState(() => atom<Selection>(clearSelection()));
  const [listsAtom] = useState(() => atom(0));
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
    const claim = (next: Selection) => {
      write(next);
      if (next.order.length === 0) return;
      for (const other of liveScopes) if (other !== scope) other.clear();
    };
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
    const listsChanged = () => store.set(listsAtom, store.get(listsAtom) + 1);

    const scope: TrackSelectionActions = {
      scopeId,
      selectionAtom,
      toggle: (key, track) => {
        markActive();
        claim(toggleKey(read(), key, track, canSelect()));
      },
      range: (toKey, additive) => {
        markActive();
        const { keys, tracks } = loaded();
        claim(selectRange(read(), keys, tracks, toKey, additive, canSelect()));
      },
      selectAllLoaded: (snapshot) => {
        const { keys, tracks } = snapshot ?? loaded();
        claim(selectAll(read(), keys, tracks, canSelect()));
      },
      allSelected: (snapshot) => {
        const sel = read();
        if (sel.order.length === 0) return false;
        const { keys, tracks } = snapshot ?? loaded();
        const can = canSelect();
        return keys.every((k, i) => sel.byKey.has(k) || !can(tracks[i]));
      },
      clear: () => {
        const sel = read();
        if (sel.order.length > 0 || sel.anchor !== null) {
          write(clearSelection());
        }
      },
      forget: (keys) => {
        const sel = read();
        const next = forgetKeys(sel, keys);
        if (next !== sel) write(next);
      },
      markActive,
      isActiveScope: () => getActiveScope() === scopeId,
      registerList: (listId, get) => {
        const entry = { get };
        lists.set(listId, entry);
        listsChanged();
        return () => {
          if (lists.get(listId) === entry) {
            lists.delete(listId);
            listsChanged();
          }
        };
      },
      listsChanged,
      listsAtom,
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
      hiddenCount: (visibleKeys) => {
        const visible = visibleKeys ?? new Set(loaded().keys);
        return read().order.filter((k) => !visible.has(k)).length;
      },
      isFiltered: () =>
        [...lists.values()].some((entry) => entry.get().filtered === true),
    };
    return scope;
  }, [store, selectionAtom, listsAtom, lists, scopeId]);

  useEffect(() => {
    liveScopes.add(actions);
    return () => {
      liveScopes.delete(actions);
    };
  }, [actions]);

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
