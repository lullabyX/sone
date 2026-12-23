import {
  useCallback,
  useContext,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { focusElement } from "../../lib/spatialNav";
import type { ParseKeys } from "i18next";
import { useAtomValue, useSetAtom } from "jotai";
import { useTranslation } from "react-i18next";
import {
  ArrowDown,
  ArrowUp,
  ArrowUpDown,
  Heart,
  Info,
  ListChecks,
  ListFilter,
  ListPlus,
  ListX,
  MoreHorizontal,
  Play,
  RefreshCw,
  Shuffle,
  Users,
  X,
} from "lucide-react";
import {
  getAlbumPage,
  getArtistPage,
  getArtistTopTracksAll,
  getFavoriteTracks,
  getMixItems,
  getPlaylistDetails,
  getPlaylistTracksPage,
} from "../../api/tidal";
import { authTokensAtom } from "../../atoms/auth";
import { pagesVersionAtom } from "../../atoms/language";
import { allPlaylistsAtom } from "../../atoms/playlists";
import {
  favoriteTrackIdsAtom,
  trackSortPrefsAtom,
  type SortOrder,
} from "../../atoms/favorites";
import { useFavorites } from "../../hooks/useFavorites";
import { usePlaylistRecommendations } from "../../hooks/usePlaylistRecommendations";
import { PlaylistEditError, usePlaylists } from "../../hooks/usePlaylists";
import { useContentPrefs } from "../../hooks/useContentPrefs";
import i18n from "../../i18n";
import { radioSubtitle } from "../../lib/radioLabel";
import { sourceLabel } from "../../lib/sourceLabel";
import {
  clear as clearSelection,
  isSelectable,
  rowKeys,
  toggle,
  type Selection,
} from "../../lib/trackSelection";
import { useToast } from "../../contexts/ToastContext";
import {
  ARTIST_TRACKS_PAGE_SIZE,
  artistTopTracksPager,
  FAVORITE_TRACKS_PAGE_SIZE,
  favoriteTracksPager,
  PLAYLIST_PAGE_SIZE,
  playlistTracksPager,
  type PlayableSource,
} from "../../lib/trackSources";
import type { AlbumDetail, MediaItemType, Playlist, Track } from "../../types";
import { getTidalImageUrl } from "../../types";
import {
  formatTotalDuration,
  getArtistImage,
  getTrackArtistDisplay,
  playlistCountLabel,
} from "../../utils/itemHelpers";
import { TvScreenContext, useTvInitialFocus, useTvNav } from "./TvNavContext";
import TidalImage, { fetchCachedImageUrl } from "../TidalImage";
import { TvButton, TvError, TvSpinner, TvTrackRow } from "./TvParts";
import { groupByVolume, type TvView } from "./tvItems";
import {
  artistsMenu,
  confirmMenu,
  tvMenuRef,
  type TvMenuArtist,
  type TvMenuItem,
} from "./tvMenu";
import { useTvPlaylistAdd } from "./tvPlaylistAdd";
import {
  playlistBusy,
  playlistRevision,
  playlistSettled,
  usePlaylistBusy,
  usePlaylistRevision,
} from "../../lib/playlistEdits";
import { useTvCarry } from "./useTvCarry";
import { useTvGrowOnFocus } from "./useTvGrowOnFocus";
import { useTvLoader } from "./useTvLoader";
import { useTvPaged } from "./useTvPaged";
import { useTvProgressive } from "./useTvProgressive";
import {
  FAVORITES_TRACK_SORT,
  TRACK_SORT_OPTIONS,
  trackSortMenu,
} from "./tvSort";

/** Cover side in the left column: its full width, unless the text and
 *  buttons below (about 15rem) would then no longer fit under it. */
const COVER_SIZE = "min(100cqw, 100cqh - 15rem)";
/** The same with room for a three-line description. */
const COVER_SIZE_DESCRIBED = "min(100cqw, 100cqh - 19rem)";
/** Longer descriptions get "About", as the desktop's "Read more". */
const LONG_DESCRIPTION = 120;

const BACK_KEYS = new Set(["Escape", "BrowserBack", "GoBack", "Backspace"]);

function isTextField(el: EventTarget): boolean {
  return (
    el instanceof HTMLElement &&
    (el.isContentEditable ||
      el.tagName === "INPUT" ||
      el.tagName === "TEXTAREA")
  );
}

/** A remote key named on the selection and move banners. */
function KeyHint({ k, label }: { k: string; label: string }) {
  return (
    <span className="flex items-center gap-[0.35rem]">
      <span className="inline-flex items-center justify-center w-[1.4rem] h-[1.4rem] rounded-full bg-th-button text-[0.75rem] font-bold text-th-text-primary">
        {k}
      </span>
      {label}
    </span>
  );
}

function descriptionParagraphs(s: string): string[] {
  return s
    .split(/\n+/)
    .map((x) => x.trim())
    .filter(Boolean);
}

type ListView = Extract<
  TvView,
  { type: "album" | "playlist" | "mix" | "favorites" | "artistTracks" }
>;

interface TrackListSpec {
  kickerKey: ParseKeys;
  subtitle?: string;
  /** Who made the playlist. */
  creator?: string;
  description?: string;
  image?: string;
  /** The image is an artist's picture: a round avatar. */
  round?: boolean;
  /** Show the liked-tracks heart tile instead of a cover image. */
  heart?: boolean;
  /** The first page, or the whole list when there is no `pager`. */
  first: Track[];
  /** Where the page after `first` starts, for a pager that steps by window. */
  firstNext?: number;
  total: number;
  pager?: NonNullable<PlayableSource["fetchPage"]>;
  /** Rows to show; tracks it rejects stay loaded but hidden. */
  include?: (t: Track) => boolean;
  /** Drop repeated track ids from the rows and from what plays (rows with
   *  `include` are always deduped; they play as loaded, as on the desktop). */
  dedupe?: boolean;
  /** For a first page that reports `hasMore` instead of a total. */
  hasMore?: boolean;
  /** One gets a "Go to" button with its name; several share an Artists button. */
  artists?: TvMenuArtist[];
  /** The album / playlist itself, handed to the like call so the
   *  collection shows it straight away (as the desktop pages do). */
  album?: AlbumDetail;
  playlist?: Playlist;
  /** What "Playing from" and the saved queue show, as on the desktop. */
  meta: PlayableSource["meta"];
  albumMode?: boolean;
  /** The stored sort the rows were loaded in (null: the list's own order). */
  sort?: SortOrder | null;
  /** The playlist's revision (playlistEdits) the rows were loaded at. */
  revision?: number;
}

const viewKey = (view: ListView) =>
  view.type === "album"
    ? `album:${view.id}`
    : view.type === "playlist"
      ? `playlist:${view.uuid}`
      : view.type === "mix"
        ? `mix:${view.mixId}`
        : view.type === "artistTracks"
          ? `artistTracks:${view.artistId}`
          : "favorites";

/** The list's key in the sort prefs the desktop pages share. */
const sortKeyOf = (view: ListView) =>
  view.type === "playlist"
    ? view.uuid
    : view.type === "favorites"
      ? "__favorites__"
      : null;

/** Keeps the first of each track id, as the desktop favorites view does. */
function dedupeById(tracks: Track[]): Track[] {
  const seen = new Set<number>();
  return tracks.filter((t) => !seen.has(t.id) && !!seen.add(t.id));
}

/** The desktop favorites filter: title, artist or album contains `q`
 *  (already lower-cased). */
function matchesTrack(t: Track, q: string): boolean {
  return (
    t.title.toLowerCase().includes(q) ||
    !!t.artist?.name?.toLowerCase().includes(q) ||
    !!t.artists?.some((a) => a.name?.toLowerCase().includes(q)) ||
    !!t.album?.title?.toLowerCase().includes(q)
  );
}

/** Square playlist art at 1080px, the largest playlist size (no 1280);
 *  640 when an image lacks it. */
async function sharpestSquare(id: string): Promise<string> {
  const base = getTidalImageUrl(id, 640);
  const large = base.replace("/640x640.", "/1080x1080.");
  if (large === base) return base;
  try {
    await fetchCachedImageUrl(large);
    return large;
  } catch {
    return base;
  }
}

/** `rows`: a playlist loads every window below that server position
 *  (Infinity: all of them), so a reload keeps the rows the page had. */
async function loadList(
  view: ListView,
  userId: number | undefined,
  sort: SortOrder | null,
  languageSwitched: boolean,
  rows = 0,
): Promise<TrackListSpec> {
  switch (view.type) {
    case "album": {
      const { page } = await getAlbumPage(view.id, { parallel: true });
      const a = page.album;
      const year = a.releaseDate?.slice(0, 4);
      const artists = [
        ...new Map(
          (a.artists?.length ? a.artists : a.artist ? [a.artist] : []).map(
            (x) => [x.id, { id: x.id, name: x.name, picture: x.picture }],
          ),
        ).values(),
      ];
      const image = getTidalImageUrl(a.cover, 1280);
      return {
        kickerKey:
          a.albumType === "SINGLE"
            ? "media.single"
            : a.albumType === "EP"
              ? "media.ep"
              : "media.album",
        subtitle: [getTrackArtistDisplay(a, ""), year]
          .filter(Boolean)
          .join(" · "),
        image,
        first: page.tracks,
        total: page.tracks.length,
        album: a,
        artists,
        meta: { type: "album", id: view.id, name: a.title, image },
        albumMode: true,
      };
    }
    case "playlist": {
      // Writes still on their way (from an earlier visit, say) land first,
      // so the rows match the server.
      await playlistSettled(view.uuid);
      const revision = playlistRevision(view.uuid);
      const pageAt = (offset: number) =>
        getPlaylistTracksPage(
          view.uuid,
          offset,
          PLAYLIST_PAGE_SIZE,
          sort?.order,
          sort?.direction,
        );
      // The first page (or `rows`); the rest load as focus nears the end.
      const [details, page] = await Promise.all([
        getPlaylistDetails(view.uuid).catch(() => null),
        pageAt(0),
      ]);
      const more = [];
      const upTo = Math.min(rows, page.totalNumberOfItems);
      for (let at = PLAYLIST_PAGE_SIZE; at < upTo; at += PLAYLIST_PAGE_SIZE) {
        more.push(pageAt(at));
      }
      const first = page.items.concat(
        ...(await Promise.all(more)).map((p) => p.items),
      );
      const storedName = details?.title ?? view.title ?? "Playlist";
      const image =
        (details?.squareImage
          ? await sharpestSquare(details.squareImage)
          : getTidalImageUrl(details?.image, 640)) || view.image;
      const creator =
        details?.creator?.name ||
        (details?.creator?.id === 0 ? "TIDAL" : undefined);
      return {
        kickerKey: "media.playlist",
        // The track count follows removals, so the page adds it.
        creator,
        description: details?.description?.trim() || undefined,
        image,
        first,
        firstNext: PLAYLIST_PAGE_SIZE * (more.length + 1),
        total: page.totalNumberOfItems,
        pager: playlistTracksPager(view.uuid, sort?.order, sort?.direction),
        playlist: details ?? undefined,
        sort,
        revision,
        meta: { type: "playlist", id: view.uuid, name: storedName, image },
      };
    }
    case "mix": {
      const mix = await getMixItems(view.mixId, { parallel: true });
      // As the desktop MixPage: what the opened card showed comes first, and
      // a track radio plays as "radio".
      const mixType = view.mixType ?? mix.mixType ?? undefined;
      const isTrackRadio = mixType === "TRACK_MIX";
      // The card's title may be from before a language switch.
      const storedName =
        (languageSwitched && !view.radioOf && mix.title) ||
        view.title ||
        mix.title ||
        (isTrackRadio ? "Track Radio" : "Mix");
      // The mix's own LARGE picture; the card's is a smaller size.
      const image = mix.image || view.image || undefined;
      const subtitle = mix.subtitle || undefined;
      const seed = isTrackRadio
        ? (view.artist ?? mix.tracks[0]?.artists?.[0] ?? mix.tracks[0]?.artist)
        : undefined;
      return {
        kickerKey: isTrackRadio ? "radio.trackRadio" : "media.mix",
        subtitle,
        image,
        first: mix.tracks,
        total: mix.tracks.length,
        artists: seed ? [{ id: seed.id, name: seed.name }] : undefined,
        meta: {
          type: isTrackRadio ? "radio" : "mix",
          id: view.mixId,
          name: storedName,
          image,
          subtitle,
          mixType,
          radioOf: view.radioOf,
        },
      };
    }
    case "favorites": {
      if (!userId) throw new Error(i18n.t("common:notSignedIn"));
      // Only the first page here; the rest load as focus nears the end.
      const { order, direction } = sort ?? FAVORITES_TRACK_SORT;
      const page = await getFavoriteTracks(
        userId,
        0,
        FAVORITE_TRACKS_PAGE_SIZE,
        order,
        direction,
      );
      return {
        kickerKey: "collection",
        // Shown as the heart tile, as in the collection and on the desktop.
        heart: true,
        first: page.items,
        firstNext: FAVORITE_TRACKS_PAGE_SIZE,
        total: page.totalNumberOfItems,
        pager: favoriteTracksPager(userId, order, direction),
        sort,
        meta: { type: "favorites", id: "favorites", name: "Loved Tracks" },
      };
    }
    case "artistTracks": {
      // The artist page (cached once visited) has the picture when the view
      // doesn't carry it, e.g. when opened from "Playing from".
      const [page, image] = await Promise.all([
        getArtistTopTracksAll(view.artistId, 0, ARTIST_TRACKS_PAGE_SIZE),
        view.image
          ? Promise.resolve(view.image)
          : (async () =>
              getArtistImage(await getArtistPage(view.artistId), 320) ||
              undefined)().catch(() => undefined),
      ]);
      return {
        kickerKey: "media.artist",
        image,
        round: true,
        first: page.items,
        // The endpoint reports no total, so no track count is shown.
        total: page.items.length,
        hasMore: page.hasMore,
        pager: artistTopTracksPager(view.artistId),
        // Its pages can overlap, as on the desktop ArtistTracksPage.
        dedupe: true,
        meta: {
          type: "artist-tracks",
          id: view.artistId,
          name: view.name,
          image,
        },
      };
    }
  }
}

/** `list` with the stored entry for `uuid` (if any) taking the name and
 *  description of its freshly loaded details. */
function refreshListed(
  list: Playlist[],
  uuid: string,
  fresh: Playlist,
): Playlist[] {
  const at = list.findIndex((p) => p.uuid === uuid);
  if (at < 0) return list;
  const p = list[at];
  const title = fresh.title || p.title;
  const description = fresh.description ?? "";
  if (title === p.title && description === p.description) return list;
  const next = list.slice();
  next[at] = { ...p, title, description };
  return next;
}

export default function TvTrackListScreen({ view }: { view: ListView }) {
  const { t } = useTranslation();
  const userId = useAtomValue(authTokensAtom)?.user_id;
  const favoriteTrackIds = useAtomValue(favoriteTrackIdsAtom);
  const sortKey = sortKeyOf(view);
  const sortPrefs = useAtomValue(trackSortPrefsAtom);
  const saved = sortKey ? sortPrefs[sortKey] : undefined;
  // Kept by value, so storage re-reads of the same prefs don't reload.
  const sortOrder = saved?.order;
  const sortDir = saved?.direction;
  const sort = useMemo(
    () =>
      sortOrder && sortDir ? { order: sortOrder, direction: sortDir } : null,
    [sortOrder, sortDir],
  );
  const setAllPlaylists = useSetAtom(allPlaylistsAtom);
  const languageSwitched = useAtomValue(pagesVersionAtom) > 0;
  const load = useCallback(
    async (rows?: number) => {
      const list = await loadList(view, userId, sort, languageSwitched, rows);
      // The stored playlists were loaded once; these details are newer (an
      // edit made on another device), so their name and description replace
      // the stored ones before the page shows.
      const fresh = list.playlist;
      if (view.type === "playlist" && fresh) {
        setAllPlaylists((prev) => refreshListed(prev, view.uuid, fresh));
      }
      return list;
    },
    [view, userId, sort, languageSwitched, setAllPlaylists],
  );
  const { data, error, retry, update } = useTvLoader(
    load,
    t("tracksLoadFailed"),
  );
  // Attached here rather than in the loader, so a like change re-filters
  // the rows without loading again.
  const spec = useMemo(
    () =>
      data && view.type === "favorites"
        ? { ...data, include: (t: Track) => favoriteTrackIds.has(t.id) }
        : data,
    [data, view.type, favoriteTrackIds],
  );

  // Loads again in the background with at least `rows` rows, keeping the
  // page (and focus) until the new list arrives; a failure shows the error
  // screen, or, `quiet`, leaves the page as it is. One at a time: a list
  // that changes again meanwhile is caught by its revision.
  const reloading = useRef(false);
  const reload = useCallback(
    (rows: number, quiet = false) => {
      if (reloading.current) return;
      reloading.current = true;
      load(rows).then(
        (d) => {
          reloading.current = false;
          update(() => d);
        },
        () => {
          reloading.current = false;
          if (!quiet) retry();
        },
      );
    },
    [load, update, retry],
  );

  useTvInitialFocus(data !== null || error !== null);

  if (error) return <TvError message={error} onRetry={retry} />;
  if (!spec) return <TvSpinner screen />;
  // The list's near-end detector needs its root at mount, so the page is
  // its own component, mounted once the spec has loaded.
  return (
    <TrackListPage
      view={view}
      spec={spec}
      userId={userId}
      sort={sort}
      reload={reload}
    />
  );
}

function TrackListPage({
  view,
  spec,
  userId,
  sort,
  reload,
}: {
  view: ListView;
  spec: TrackListSpec;
  userId?: number;
  /** The stored sort; the rows still show `spec.sort` until it reloads. */
  sort: SortOrder | null;
  reload: (rows: number, quiet?: boolean) => void;
}) {
  const { t } = useTranslation(["tv", "common", "menus", "library"]);
  const nav = useTvNav();
  const fav = useFavorites();
  const { removeTrackFromPlaylist, removePlaylistEntries } = usePlaylists();
  const { addOrOffer } = useTvPlaylistAdd(nav.openMenu);
  const listRef = useRef<HTMLDivElement>(null);
  const recsRef = useRef<HTMLElement>(null);
  const sideRef = useRef<HTMLElement>(null);
  const { showToast } = useToast();
  const { active } = useContext(TvScreenContext);
  // A playlist's writes are shared by every page and menu (playlistEdits).
  // Removals go out one at a time, each naming its entry by its own id. The
  // rows match the server while its revision is the
  // one they loaded at plus this page's own removals: any other write (from
  // another page, a menu, the MCP server, a recommendation added here)
  // reloads the rows, quietly while the page is shown, or once it is shown
  // again; a removal chosen before that reloads first.
  const uuid = view.type === "playlist" ? view.uuid : "";
  const busy = usePlaylistBusy(uuid);
  const revision = usePlaylistRevision(uuid);
  const rowsRevision = useRef(spec.revision);
  const outdated = () =>
    uuid !== "" && playlistRevision(uuid) !== rowsRevision.current;
  // A reload keeps as many rows as are loaded (all of them once the whole
  // list is in, with the recommendations under it).
  const keepRows = useRef(0);
  const reloadChanged = () => {
    showToast(t("trackList.changed"));
    reload(keepRows.current);
  };
  useEffect(() => {
    if (active && uuid && revision !== rowsRevision.current) {
      reload(keepRows.current, true);
    }
  }, [active, uuid, revision, spec, reload]);
  const [countDelta, setCountDelta] = useState(0);
  const [countSpec, setCountSpec] = useState(spec);
  if (countSpec !== spec) {
    setCountSpec(spec);
    setCountDelta(0);
  }

  const pagedKey = spec.sort
    ? `${viewKey(view)}:${spec.sort.order}:${spec.sort.direction}`
    : viewKey(view);
  const paged = useTvPaged(spec.pager ?? null, pagedKey, {
    items: spec.first,
    hasMore:
      !!spec.pager &&
      (spec.hasMore ?? (spec.firstNext ?? spec.first.length) < spec.total),
    nextOffset: spec.firstNext,
  });
  useLayoutEffect(() => {
    keepRows.current = paged.hasMore ? paged.offset : Infinity;
  });
  // Un-liking a loaded track moves every later one up a position on the
  // server, so the next page starts one earlier.
  const likedIds = useAtomValue(favoriteTrackIdsAtom);
  const likedBefore = useRef(likedIds);
  const { shift, hasMore: pagedHasMore, items: pagedItems } = paged;
  useEffect(() => {
    const before = likedBefore.current;
    likedBefore.current = likedIds;
    if (view.type !== "favorites" || !pagedHasMore) return;
    const loaded = new Set(pagedItems.map((t) => t.id));
    let gone = 0;
    for (const id of before) {
      if (!likedIds.has(id) && loaded.has(id)) gone++;
    }
    if (gone) shift(-gone);
    // Only a like change moves the offset; new pages don't.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [likedIds]);
  const inPlaylist = useMemo(
    () => new Set(paged.items.map((t) => t.id)),
    [paged.items],
  );
  // Recommendations show once every row has loaded, so this leaves out
  // every track the playlist has.
  const recs = usePlaylistRecommendations(uuid, inPlaylist);
  const rows = useMemo(
    () =>
      spec.include
        ? dedupeById(paged.items).filter(spec.include)
        : spec.dedupe
          ? dedupeById(paged.items)
          : paged.items,
    [paged.items, spec.include, spec.dedupe],
  );
  // Select mode: A ticks rows instead of playing them, the Menu key acts on
  // every ticked one, Back ends it. It also ends when the screen is left.
  const contentPrefs = useContentPrefs();
  const canSelect = (t: Track) => isSelectable(t, contentPrefs);
  const [selection, setSelection] = useState<Selection>(clearSelection);
  const keys = useMemo(() => rowKeys(rows), [rows]);
  const picked = useMemo(
    () => rows.filter((_, i) => selection.byKey.has(keys[i])),
    [rows, keys, selection],
  );
  const selecting = picked.length > 0;
  const [wasActive, setWasActive] = useState(active);
  if (wasActive !== active) {
    setWasActive(active);
    if (!active && selection.order.length > 0) setSelection(clearSelection());
  }
  const tick = (key: string, track: Track) =>
    setSelection((s) => toggle(s, key, track, canSelect));
  // On the whole screen, so Back from the side panel ends selecting too.
  // Menus and prompts render outside it.
  const onScreenKeyDown = (e: React.KeyboardEvent) => {
    if (carry.onKeyDown(e)) return;
    if (!selecting || e.ctrlKey || e.altKey || e.metaKey) return;
    if (!BACK_KEYS.has(e.key)) return;
    if (e.key === "Backspace" && isTextField(e.target)) return;
    e.preventDefault();
    if (!e.repeat) setSelection(clearSelection());
  };
  // A filter needs every page: it loads the rest and keeps loading after a
  // retry or a re-sort while it is on.
  const [query, setQuery] = useState("");
  const filtering = query !== "";
  const loadingAll = filtering && paged.hasMore && !paged.moreError;
  const { loadAll } = paged;
  useEffect(() => {
    if (filtering && !paged.moreError) void loadAll();
  }, [filtering, paged.moreError, loadAll, pagedKey, spec.first]);
  // Filtered rows keep their number in the whole list. Each is keyed by its
  // track and which repeat of it it is, so a row (and the focus on it)
  // stays when rows before it come or go.
  const listed = useMemo(() => {
    const q = query.toLowerCase();
    const repeats = new Map<number, number>();
    const all = rows.map((track, pos) => {
      const n = repeats.get(track.id) ?? 0;
      repeats.set(track.id, n + 1);
      return { track, pos, key: `${track.id}:${n}` };
    });
    return q ? all.filter(({ track }) => matchesTrack(track, q)) : all;
  }, [rows, query]);
  // Selected rows the filter hides; the banner names them.
  const hiddenByFilter = filtering
    ? picked.length -
      listed.filter(({ pos }) => selection.byKey.has(keys[pos])).length
    : 0;
  // A multi-disc album lists each disc under its own heading, numbered from
  // 1; `start` is the flat position of the disc's first row.
  const discs = useMemo(() => {
    if (view.type !== "album") return null;
    const groups = groupByVolume(rows);
    if (groups.size < 2) return null;
    let start = 0;
    return [...groups].map(([vol, tracks]) => {
      const disc = { vol, tracks, start };
      start += tracks.length;
      return disc;
    });
  }, [view.type, rows]);
  // A complete list (album, mix) renders in chunks as focus moves down.
  const win = useTvProgressive(spec.pager ? 0 : rows.length, {
    initial: 60,
    step: 60,
  });
  const shown = spec.pager ? Infinity : win.shown;
  const shownDiscs = discs?.filter((d) => d.start < shown);
  // No new page while writes are in flight: their offsets would shift
  // under the fetch.
  const grow = spec.pager ? (busy ? null : paged.loadMore) : win.grow;
  useTvGrowOnFocus(
    listRef,
    spec.pager ? listed.length : win.shown,
    filtering ? null : grow,
  );

  const playable = (): PlayableSource =>
    spec.pager
      ? {
          meta: spec.meta,
          loaded: paged.items,
          fetchPage: spec.pager,
          nextOffset: paged.offset,
          hasMore: paged.hasMore,
          include: spec.include,
          dedupe: spec.dedupe,
        }
      : { meta: spec.meta, loaded: paged.items, albumMode: spec.albumMode };
  // A name or description edited from "Edit details" shows here at once.
  const listedPlaylist = useAtomValue(allPlaylistsAtom).find(
    (p) => view.type === "playlist" && p.uuid === view.uuid,
  );
  // `storedName` goes into the queue and the collection, `title` is shown.
  const storedName = listedPlaylist?.title || spec.meta.name;
  const title =
    view.type === "artistTracks"
      ? t("trackList.topTracksOf", { artist: view.name })
      : listedPlaylist?.title || sourceLabel(spec.meta);
  const media: MediaItemType | null =
    view.type === "album"
      ? { type: "album", id: view.id, title: storedName, cover: spec.image }
      : view.type === "playlist"
        ? {
            type: "playlist",
            uuid: view.uuid,
            title: storedName,
            image: spec.image,
          }
        : view.type === "mix"
          ? {
              type: "mix",
              mixId: view.mixId,
              title: storedName,
              image: spec.image,
              radioOf: spec.meta.radioOf,
            }
          : null;
  // The More button's menu; the Menu key opens it from the page's buttons.
  const pageMenu = media
    ? () =>
        nav.mediaMenu(media, true, { creatorId: spec.playlist?.creator?.id })
    : undefined;
  const liked =
    view.type === "album"
      ? fav.favoriteAlbumIds.has(view.id)
      : view.type === "playlist"
        ? fav.favoritePlaylistUuids.has(view.uuid)
        : view.type === "mix"
          ? fav.favoriteMixIds.has(view.mixId)
          : false;
  const toggleLike = () => {
    const run =
      view.type === "album"
        ? liked
          ? fav.removeFavoriteAlbum(view.id)
          : fav.addFavoriteAlbum(view.id, spec.album)
        : view.type === "playlist"
          ? liked
            ? fav.removeFavoritePlaylist(view.uuid)
            : fav.addFavoritePlaylist(view.uuid, spec.playlist)
          : view.type === "mix"
            ? liked
              ? fav.removeFavoriteMix(view.mixId)
              : fav.addFavoriteMix(view.mixId, {
                  id: view.mixId,
                  title: storedName,
                  subTitle: spec.subtitle ?? "",
                  mixType: spec.meta?.mixType,
                  images: spec.image
                    ? {
                        SMALL: { url: spec.image },
                        MEDIUM: { url: spec.image },
                      }
                    : undefined,
                })
            : null;
    run?.catch(() => {});
  };
  // Same rule as the desktop: only the user's own playlists are editable.
  const ownPlaylist =
    view.type === "playlist" &&
    userId != null &&
    spec.playlist?.creator?.id === userId;
  const setSortPrefs = useSetAtom(trackSortPrefsAtom);
  const sortKey = sortKeyOf(view);
  const shownSort =
    view.type === "favorites" ? (sort ?? FAVORITES_TRACK_SORT) : sort;
  const sortedByKey = TRACK_SORT_OPTIONS.find(
    (o) => o.value === (shownSort?.order ?? null),
  )?.sortedByKey;
  const SortIcon = !shownSort
    ? ArrowUpDown
    : shownSort.direction === "ASC"
      ? ArrowUp
      : ArrowDown;
  // A re-sorted list loads from the server, where removals still in flight
  // have not landed yet; it would show those rows again.
  const removalsPending = () => {
    if (!uuid || !playlistBusy(uuid)) return false;
    showToast(t("trackList.removalsPending"));
    return true;
  };
  const artists = spec.artists ?? [];
  const goToArtist = (a: { id: number; name: string }) =>
    nav.push({ type: "artist", id: a.id, name: a.name });
  const openSort = () => {
    if (!sortKey || removalsPending()) return;
    nav.openMenu(
      trackSortMenu({
        current: sort,
        own: ownPlaylist,
        favorites: view.type === "favorites",
        onPick: (s) => {
          if (removalsPending()) return;
          setSortPrefs((prev) => {
            const next = { ...prev };
            if (s) next[sortKey] = s;
            else delete next[sortKey];
            return next;
          });
        },
      }),
    );
  };
  const openFilter = async () => {
    const q = await nav.prompt({
      title: t("filter.titleLovedTracks"),
      initial: query,
      confirm: t("filter.apply"),
      allowEmpty: true,
      placeholder: t("filter.hint.tracks"),
    });
    if (q !== null) setQuery(q);
  };
  const clearFilter = () => {
    setQuery("");
    // The Clear button goes away with the filter.
    requestAnimationFrame(() => {
      const b = sideRef.current?.querySelector<HTMLElement>(
        '[data-control="filter"]',
      );
      if (b) focusElement(b);
    });
  };
  // The button goes away while the page loads: focus then moves to the
  // first new row, or back to the button when the page added none, once
  // the page is in.
  const focusFrom = useRef<number | null>(null);
  const loadMore = () => {
    if (removalsPending()) return;
    focusFrom.current = listed.length;
    void paged.loadMore();
  };
  useLayoutEffect(() => {
    const from = focusFrom.current;
    const list = listRef.current;
    if (from === null || paged.loadingMore || !list) return;
    focusFrom.current = null;
    const current = document.activeElement;
    if (current && current !== document.body && current.isConnected) return;
    const next =
      list
        .querySelector(`[data-tv-index="${from}"]`)
        ?.querySelector<HTMLElement>("[data-tv-focusable]") ??
      list.querySelector<HTMLElement>('[data-control="load-more"]');
    if (next) focusElement(next);
  }, [paged.loadingMore, listed]);
  // Where focus last was among the rows. A reload that takes that row away
  // puts focus on the same track (its nearest copy), else on the row now in
  // its place.
  const lastRow = useRef<{ id: string; at: number } | null>(null);
  const noteRow = (el: EventTarget) => {
    const row =
      el instanceof HTMLElement
        ? el.closest<HTMLElement>("[data-tv-row-id]")
        : null;
    lastRow.current = row
      ? { id: row.dataset.tvRowId!, at: Number(row.dataset.tvIndex) }
      : null;
  };
  const shownSpec = useRef(spec);
  useLayoutEffect(() => {
    rowsRevision.current = spec.revision;
    if (shownSpec.current === spec) return;
    shownSpec.current = spec;
    const last = lastRow.current;
    const current = document.activeElement;
    if (!last || (current && current !== document.body && current.isConnected))
      return;
    const all = Array.from(
      listRef.current?.querySelectorAll<HTMLElement>("[data-tv-row-id]") ?? [],
    );
    const gap = (r: HTMLElement) =>
      Math.abs(Number(r.dataset.tvIndex) - last.at);
    const same = all
      .filter((r) => r.dataset.tvRowId === last.id)
      .sort((a, b) => gap(a) - gap(b))[0];
    const row = same ?? all[Math.min(last.at, all.length - 1)];
    const next = row?.querySelector<HTMLElement>("[data-tv-focusable]");
    if (next) focusElement(next);
  }, [spec]);
  // The row at `idx` went away while it had focus: move focus to the row
  // that took its place (or the new last one), once the menu has closed and
  // the list has re-rendered. Rows are found by position: blocked rows have
  // no menu, so counting menus would skip them.
  const refocusRowAt = (idx: number) =>
    requestAnimationFrame(() =>
      requestAnimationFrame(() => {
        const list = listRef.current;
        if (!list) return;
        const rowCount = list.querySelectorAll("[data-tv-index]").length;
        const next = list
          .querySelector(`[data-tv-index="${Math.min(idx, rowCount - 1)}"]`)
          ?.querySelector<HTMLElement>("[data-tv-focusable]");
        if (next) focusElement(next);
      }),
    );
  const removeFromPlaylist = (track: Track) => {
    if (!uuid) return;
    if (outdated()) {
      reloadChanged();
      return;
    }
    // Found by identity in the list as it is now, so an earlier removal
    // still in flight cannot shift it onto the wrong row.
    const idx = paged.remove(track);
    if (idx < 0) return;
    setCountDelta((d) => d - 1);
    removeTrackFromPlaylist(uuid, track, { positional: true }).then(
      (sent) => {
        if (sent)
          showToast(
            t("menus:track.removedFromPlaylist", { title: track.title }),
          );
      },
      () => {
        showToast(t("menus:track.removeFailed"), "error");
        reload(keepRows.current);
      },
    );
    // This page's own removal: its rows already show it.
    rowsRevision.current = playlistRevision(uuid);
    refocusRowAt(idx);
  };
  const loadedItems = useRef(paged.items);
  useLayoutEffect(() => {
    loadedItems.current = paged.items;
  });
  // Entries are named by their own ids, so rows reloaded since the menu
  // opened are still found.
  const removeSelected = (entryIds: Set<string>) => {
    if (!uuid) return;
    if (outdated()) {
      reloadChanged();
      return;
    }
    const items = loadedItems.current;
    const tracks = items.filter((t) => t.itemUuid && entryIds.has(t.itemUuid));
    setSelection(clearSelection());
    if (tracks.length === 0) return;
    const positions = tracks.map((t) => items.indexOf(t));
    for (const t of tracks) paged.remove(t);
    const n = tracks.length;
    setCountDelta((d) => d - n);
    removePlaylistEntries(uuid, tracks).then(
      (removed) =>
        showToast(
          removed.length === n
            ? t("trackList.removedSongs", { count: n })
            : t("trackList.removedSomeSongs", {
                done: removed.length,
                count: n,
              }),
        ),
      (err) => {
        const landed = err instanceof PlaylistEditError ? err.removed : [];
        showToast(
          landed.length > 0
            ? t("trackList.removedSomeSongs", {
                done: landed.length,
                count: n,
              })
            : t("trackList.removeSongsFailed", { count: n }),
          "error",
        );
        reload(keepRows.current);
      },
    );
    rowsRevision.current = playlistRevision(uuid);
    const at = lastRow.current?.at;
    if (at !== undefined && positions.includes(at)) {
      refocusRowAt(at - positions.filter((p) => p < at).length);
    }
  };
  const carry = useTvCarry({
    uuid,
    enabled: ownPlaylist && !sort && !spec.sort && !filtering,
    active,
    rowsKey: spec,
    latest: paged.latest,
    reorder: paged.reorder,
    loadMore: paged.loadMore,
    loadAll: paged.loadAll,
    rowsRevision,
    stale: () => {
      if (!outdated()) return false;
      reloadChanged();
      return true;
    },
    reload: () => reload(keepRows.current),
    clearSelection: () => setSelection(clearSelection()),
    focusRow: (i) => {
      const next = listRef.current
        ?.querySelector(`[data-tv-index="${i}"]`)
        ?.querySelector<HTMLElement>("[data-tv-focusable]");
      if (next) focusElement(next);
    },
  });
  const selectionMenu = () => {
    const extra: TvMenuItem[] = [];
    const n = picked.length;
    if (ownPlaylist) {
      extra.push(carry.moveItem(picked));
      const entryIds = new Set(
        picked.flatMap((t) => (t.itemUuid ? [t.itemUuid] : [])),
      );
      extra.push({
        label: t("trackList.removeFromThis"),
        icon: ListX,
        submenu: () =>
          confirmMenu({
            title: t("trackList.removeSongsTitle", { count: n }),
            confirmLabel: t("common:remove"),
            icon: ListX,
            onConfirm: () => removeSelected(entryIds),
          }),
      });
    }
    extra.push({
      label: t("selection.stop"),
      icon: X,
      onSelect: () => setSelection(clearSelection()),
    });
    return nav.tracksMenu(picked, extra);
  };
  // Focus moves to the recommendation that took the added one's place (or
  // the new last one). The rows reload with the added track once it has
  // landed (where the server puts it is not assumed).
  const refocusRecAt = (slot: number) =>
    requestAnimationFrame(() =>
      requestAnimationFrame(() => {
        const all = recsRef.current?.querySelectorAll(".tv-track-row");
        const next = all?.[
          Math.min(slot, all.length - 1)
        ]?.querySelector<HTMLElement>("[data-tv-focusable]");
        if (next) focusElement(next);
      }),
    );
  const addRecommendation = async (track: Track, slot: number) => {
    if (!uuid) return;
    recs.removeLocal(track.id);
    refocusRecAt(slot);
    const before = shownSpec.current;
    try {
      if (await addOrOffer({ uuid, title }, track)) {
        // A reload that already landed counts it.
        if (shownSpec.current === before) setCountDelta((d) => d + 1);
        showToast(t("library:playlist.trackAdded", { title: track.title }));
      }
    } catch {
      recs.restore(track);
      showToast(t("common:addTracksFailed", { count: 1 }), "error");
    }
  };
  // As the desktop: once every row has loaded, and only under some rows.
  const showRecs =
    view.type === "playlist" &&
    !paged.hasMore &&
    rows.length > 0 &&
    recs.visible.length > 0;
  const refreshRecs = () => {
    if (!recs.loading) void recs.refresh();
  };
  // A refresh that comes back empty takes the section (and the focused
  // Refresh button) away: focus goes to the last row, or Play.
  const hadRecs = useRef(showRecs);
  useLayoutEffect(() => {
    const had = hadRecs.current;
    hadRecs.current = showRecs;
    if (!had || showRecs) return;
    const current = document.activeElement;
    if (current && current !== document.body && current.isConnected) return;
    const next =
      listRef.current
        ?.querySelector(`[data-tv-index="${rows.length - 1}"]`)
        ?.querySelector<HTMLElement>("[data-tv-focusable]") ??
      sideRef.current?.querySelector<HTMLElement>('[data-control="play"]');
    if (next) focusElement(next);
  }, [showRecs, rows.length]);
  // `position` is the row's flat index in the list, `number` the one shown,
  // `at` its index in `rows`.
  const renderRow = (
    key: string,
    track: Track,
    position: number,
    number: number,
    at: number,
  ) => {
    const selKey = keys[at];
    const extra: TvMenuItem[] = [];
    if (canSelect(track)) {
      extra.push({
        label: t("common:select"),
        icon: ListChecks,
        onSelect: () => tick(selKey, track),
      });
    }
    if (ownPlaylist) {
      extra.push(carry.moveItem([track]), {
        label: t("trackList.removeFromThis"),
        icon: ListX,
        onSelect: () => removeFromPlaylist(track),
      });
    }
    return (
      <TvTrackRow
        key={key}
        rowId={String(track.id)}
        track={track}
        index={position}
        position={position}
        number={number}
        entry={position === 0}
        menuExtra={extra}
        menu={selecting ? selectionMenu : undefined}
        selected={selection.byKey.has(selKey)}
        carried={!!track.itemUuid && !!carry.carried?.has(track.itemUuid)}
        showCover={view.type !== "album"}
        blockedNoMenu
        onSelect={() =>
          selecting
            ? tick(selKey, track)
            : void nav.playSource(playable(), { startAt: track })
        }
      />
    );
  };

  // A paged list's loaded rows are not the whole list, so it shows its
  // track count instead of a running time.
  const totalSecs = spec.pager
    ? 0
    : rows.reduce((s, t) => s + (t.duration ?? 0), 0);
  const count = spec.total - (paged.items.length - rows.length);

  // Same as the desktop pages: Play follows the shuffle setting, Shuffle is
  // a one-off shuffled run that leaves the setting alone.
  const playAll = () => void nav.playSource(playable());
  const shufflePlay = () => void nav.playSource(playable(), { shuffle: true });

  const subtitle = [
    view.type === "favorites"
      ? t("common:count.tracks", { count })
      : spec.creator
        ? t("common:byName", { name: spec.creator })
        : spec.subtitle ||
          (spec.meta.radioOf && radioSubtitle(spec.meta.radioOf)),
    view.type === "playlist"
      ? playlistCountLabel(
          (spec.playlist?.numberOfTracks ?? 0) + countDelta,
          spec.playlist?.numberOfVideos,
        )
      : undefined,
    totalSecs > 0 ? formatTotalDuration(totalSecs) : undefined,
  ]
    .filter(Boolean)
    .join(" · ");
  const description =
    listedPlaylist?.description != null
      ? listedPlaylist.description.trim() || undefined
      : spec.description;
  // The cover takes what the text and buttons under it leave, so a long title
  // or a second row of buttons never gets squeezed and clipped.
  const infoRef = useRef<HTMLDivElement>(null);
  const [infoHeight, setInfoHeight] = useState<number | null>(null);
  useLayoutEffect(() => {
    const el = infoRef.current;
    if (!el) return;
    const measure = () => setInfoHeight(el.offsetHeight || null);
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  }, []);
  const coverSize =
    infoHeight != null
      ? `min(100cqw, 100cqh - ${infoHeight}px)`
      : description
        ? COVER_SIZE_DESCRIBED
        : COVER_SIZE;
  // "Read more" whenever the clamped description is cut off; the length rule
  // covers layouts that can't be measured.
  const descriptionRef = useRef<HTMLParagraphElement>(null);
  const [descriptionCut, setDescriptionCut] = useState(false);
  useLayoutEffect(() => {
    const el = descriptionRef.current;
    if (!el) return setDescriptionCut(false);
    const check = () =>
      setDescriptionCut(el.scrollHeight > el.clientHeight + 1);
    check();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(check);
    observer.observe(el);
    return () => observer.disconnect();
  }, [description]);
  const readMore =
    !!description &&
    (descriptionCut ||
      description.length > LONG_DESCRIPTION ||
      description.includes("\n"));
  const openAbout = () =>
    nav.openMenu({
      title: t("trackList.about"),
      subtitle: title,
      wide: true,
      items: descriptionParagraphs(description ?? "").map((p) => ({
        label: p,
        multiline: true,
      })),
    });

  // Cover, title and actions stay in a column on the left while the tracks
  // scroll on the right, so a wide TV screen is not mostly empty. The column
  // is a side panel for the spatial navigation: Left from any track reaches
  // it (landing on the button used last), Right goes back to the tracks.
  return (
    <div className="flex h-full" onKeyDown={onScreenKeyDown}>
      <aside
        ref={(el) => {
          sideRef.current = el;
          if (pageMenu) tvMenuRef(pageMenu)(el);
        }}
        data-tv-has-menu={pageMenu ? true : undefined}
        data-tv-side
        data-tv-remember
        className="w-[32rem] shrink-0 h-full overflow-hidden flex flex-col justify-center pl-[3rem] pr-[1.5rem] py-[1.5rem]"
        style={{ containerType: "size" }}
      >
        <div
          className={`aspect-square shrink-0 overflow-hidden ${spec.round ? "rounded-full" : "rounded-[0.8rem]"} bg-th-surface shadow-2xl`}
          style={{ width: coverSize }}
        >
          {spec.heart ? (
            <div className="w-full h-full flex items-center justify-center bg-gradient-to-br from-th-accent to-th-surface">
              <Heart
                className="w-[38%] h-[38%] text-white"
                fill="currentColor"
              />
            </div>
          ) : (
            <TidalImage
              src={spec.image || undefined}
              alt={title}
              type={spec.round ? "artist" : "album"}
              className="w-full h-full"
            />
          )}
        </div>
        <div ref={infoRef} className="flex shrink-0 flex-col">
          <p className="mt-[1.4rem] text-[0.75rem] font-bold uppercase tracking-[0.15em] text-th-text-muted">
            {t(`common:${spec.kickerKey}`)}
          </p>
          <h1 className="text-[1.8rem] font-extrabold leading-tight text-th-text-primary line-clamp-2">
            {title}
          </h1>
          {subtitle && (
            <p className="mt-[0.3rem] text-[0.8rem] text-th-text-secondary line-clamp-2">
              {subtitle}
            </p>
          )}
          {description && (
            <p
              ref={descriptionRef}
              className="mt-[0.3rem] text-[0.8rem] text-th-text-muted line-clamp-3"
            >
              {description}
            </p>
          )}
          {filtering && (
            <p className="mt-[0.3rem] text-[0.8rem] text-th-text-secondary truncate">
              {t("filter.current", { query })}
            </p>
          )}
          {/* Play and Shuffle share the first line, the smaller actions the
            second, so nothing wraps awkwardly in the narrow column. */}
          <div
            className="mt-[1.2rem] grid grid-cols-2 gap-[0.7rem]"
            style={{ width: coverSize }}
          >
            <TvButton
              primary
              autoFocus
              icon={<Play className="w-[1rem] h-[1rem]" fill="currentColor" />}
              label={t("common:play")}
              control="play"
              onClick={playAll}
            />
            <TvButton
              icon={<Shuffle className="w-[1rem] h-[1rem]" />}
              label={t("common:shufflePlay")}
              onClick={shufflePlay}
            />
          </div>
          <div className="mt-[0.8rem] flex flex-wrap gap-[0.7rem]">
            {media && (
              <TvButton
                title={t(liked ? "collection.remove" : "collection.add")}
                active={liked}
                icon={
                  <Heart
                    className="w-[1rem] h-[1rem]"
                    fill={liked ? "currentColor" : "none"}
                  />
                }
                onClick={toggleLike}
              />
            )}
            {pageMenu && (
              <TvButton
                title={t("common:moreOptions")}
                icon={<MoreHorizontal className="w-[1rem] h-[1rem]" />}
                onClick={() => nav.openMenu(pageMenu())}
              />
            )}
            {readMore && (
              <TvButton
                title={t("common:readMore")}
                icon={<Info className="w-[1rem] h-[1rem]" />}
                onClick={openAbout}
              />
            )}
            {sortKey && (
              <TvButton
                label={t(sortedByKey ?? "sort.open")}
                icon={<SortIcon className="w-[1rem] h-[1rem]" />}
                onClick={openSort}
              />
            )}
            {view.type === "favorites" && (
              <TvButton
                label={t("filter.open")}
                control="filter"
                icon={<ListFilter className="w-[1rem] h-[1rem]" />}
                onClick={() => void openFilter()}
              />
            )}
            {filtering && (
              <TvButton
                label={t("filter.clear")}
                icon={<X className="w-[1rem] h-[1rem]" />}
                onClick={clearFilter}
              />
            )}
            {artists.length > 1 ? (
              <TvButton
                label={t("common:media.artists")}
                icon={<Users className="w-[1rem] h-[1rem]" />}
                onClick={() =>
                  nav.openMenu(
                    artistsMenu(t("common:media.artists"), artists, goToArtist),
                  )
                }
              />
            ) : (
              artists.map((a) => (
                <TvButton
                  key={a.id}
                  label={a.name}
                  title={t("trackList.goToArtist", { artist: a.name })}
                  onClick={() => goToArtist(a)}
                />
              ))
            )}
          </div>
        </div>
      </aside>
      <div className="relative flex-1 min-w-0 h-full">
        {/* Over the list's top padding, so neither focus nor scroll moves
          when it shows. */}
        <div
          aria-live="polite"
          className="pointer-events-none absolute top-0 left-[0.5rem] right-[2rem] z-10"
        >
          {carry.carried ? (
            <div className="flex h-[2.5rem] items-center gap-[1.2rem] bg-th-base px-[1rem] text-[0.75rem] text-th-text-secondary">
              <span className="text-[0.85rem] font-bold text-th-accent">
                {t("carry.moving", { count: carry.carried.size })}
              </span>
              <KeyHint k="↑↓" label={t("carry.moveKey")} />
              <KeyHint k="A" label={t("carry.dropKey")} />
              <KeyHint k="B" label={t("carry.cancelKey")} />
            </div>
          ) : (
            selecting && (
              <div className="flex h-[2.5rem] items-center gap-[1.2rem] bg-th-base px-[1rem] text-[0.75rem] text-th-text-secondary">
                <span className="text-[0.85rem] font-bold text-th-accent">
                  {t("menus:selection.selected", { count: picked.length })}
                </span>
                {hiddenByFilter > 0 && (
                  <span>{`· ${t("menus:selection.hiddenByFilter", { count: hiddenByFilter })}`}</span>
                )}
                <KeyHint k="A" label={t("selection.toggleKey")} />
                <KeyHint k="X" label={t("selection.actionsKey")} />
                <KeyHint k="B" label={t("selection.doneKey")} />
              </div>
            )
          )}
        </div>
        <div
          ref={listRef}
          onFocus={(e) => noteRow(e.target)}
          data-tv-remember
          data-tv-scroll-root
          data-tv-loading={paged.loadingMore || loadingAll || undefined}
          className="tv-scroll h-full overflow-y-auto pl-[0.5rem] pr-[2rem] pt-[2.5rem] pb-[3rem]"
          style={
            selecting || carry.carried
              ? { scrollPaddingTop: "2.5rem" }
              : undefined
          }
        >
          {listed.length === 0 && !paged.hasMore ? (
            <p className="px-[1rem] text-[0.85rem] text-th-text-muted">
              {filtering
                ? t("trackList.noMatches", { query })
                : t("trackList.empty")}
            </p>
          ) : shownDiscs ? (
            shownDiscs.map(({ vol, tracks, start }) => (
              // A disc's first row scrolls into view with its heading.
              <section
                key={vol}
                className="[&>.tv-track-row:first-of-type_.tv-track]:scroll-mt-[3rem]"
              >
                <h2
                  className={`px-[1rem] pb-[0.5rem] text-[0.95rem] font-semibold text-th-text-secondary${
                    start > 0 ? " pt-[1.5rem]" : ""
                  }`}
                >
                  {t("library:album.volume", { number: vol })}
                </h2>
                {tracks
                  .slice(0, shown - start)
                  .map((track, n) =>
                    renderRow(
                      `${track.id}:${start + n}`,
                      track,
                      start + n,
                      n + 1,
                      start + n,
                    ),
                  )}
              </section>
            ))
          ) : (
            listed
              .slice(0, shown)
              .map(({ track, pos, key }, i) =>
                renderRow(key, track, i, pos + 1, pos),
              )
          )}
          {(paged.loadingMore || loadingAll) && (
            <p className="px-[1rem] py-[1rem] text-[0.85rem] text-th-text-muted">
              {t("common:loading")}
            </p>
          )}
          {paged.moreError && (
            <div className="flex items-center gap-[1rem] px-[1rem] py-[1rem]">
              <p className="text-[0.85rem] text-th-text-secondary">
                {t("loadMoreFailed")}
              </p>
              <TvButton label={t("tryAgain")} onClick={paged.retry} />
            </div>
          )}
          {showRecs && (
            <section ref={recsRef} className="mt-[2rem]">
              <h2 className="px-[1rem] pb-[0.6rem] text-[1.1rem] font-bold text-th-text-primary">
                {t("trackList.recommended")}
              </h2>
              {recs.visible.map((track, i) => (
                <TvTrackRow
                  key={`rec:${track.id}`}
                  track={track}
                  index={i}
                  position={rows.length + i}
                  menuExtra={
                    ownPlaylist
                      ? [
                          {
                            label: t("menus:trackList.addToThisPlaylist"),
                            icon: ListPlus,
                            onSelect: () => addRecommendation(track, i),
                          },
                        ]
                      : undefined
                  }
                  showCover
                  blockedNoMenu
                  onSelect={() =>
                    void nav.playSource(
                      {
                        meta: {
                          type: "playlist-recs",
                          id: view.uuid,
                          name: `${storedName}: Recommended`,
                        },
                        loaded: recs.visible,
                      },
                      { startAt: track },
                    )
                  }
                />
              ))}
              <div className="px-[1rem] pt-[1rem]">
                <TvButton
                  label={t("common:refresh")}
                  icon={<RefreshCw className="w-[1rem] h-[1rem]" />}
                  onClick={refreshRecs}
                />
              </div>
            </section>
          )}
          {/* Reachable when a page adds no shown rows, so focus never nears
            the end again. */}
          {paged.hasMore &&
            !paged.loadingMore &&
            !paged.moreError &&
            !loadingAll && (
              <div className="px-[1rem] py-[1rem]">
                <TvButton
                  label={t("loadMore")}
                  control="load-more"
                  onClick={loadMore}
                />
              </div>
            )}
        </div>
      </div>
    </div>
  );
}
