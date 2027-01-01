import { Folder, HardDrive, RefreshCw, Shuffle } from "lucide-react";
import {
  memo,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { useTranslation } from "react-i18next";
import { useAtom, useAtomValue } from "jotai";
import { scanLocalLibrary } from "../../api/local";
import {
  DEFAULT_LOCAL_SORT,
  localLibraryAtom,
  localScanningAtom,
  localScanProgressAtom,
  localSortAtom,
} from "../../atoms/local";
import { useToast } from "../../contexts/ToastContext";
import { useNavigation } from "../../hooks/useNavigation";
import { usePlaySource } from "../../hooks/usePlaySource";
import { useRestoreLoader } from "../../hooks/useRestoreLoader";
import { useViewTab } from "../../hooks/useViewTab";
import i18n from "../../i18n";
import { formatDate } from "../../lib/localeFormat";
import {
  filterLocalAlbums,
  sortLocalAlbums,
  filterLocalSongs,
  localAlbumArtist,
  localAlbumPlayable,
  localAlbumSongs,
  songsOfLocalAlbums,
  sortLocalSongs,
  type LocalSort,
} from "../../lib/localTracks";
import {
  getTidalImageUrl,
  type LocalAlbum,
  type LocalLibrary,
  type Track,
} from "../../types";
import DebouncedFilterInput from "../DebouncedFilterInput";
import MediaCard from "../MediaCard";
import MediaGrid from "../MediaGrid";
import PageContainer from "../PageContainer";
import SourcePlayButton from "../SourcePlayButton";
import TidalImage from "../TidalImage";
import TrackList from "../TrackList";
import LocalFoldersDialog, { AddFolderButton } from "./LocalFoldersDialog";
import LocalNotLoaded from "./LocalNotLoaded";

const TABS = ["songs", "albums"] as const;
const storedName = "Local";
const SOURCE = { type: "local", id: "local", name: storedName };
const ALBUMS_PER_PAGE = 120;
const SCAN_START_MS = 3000;

const buttonClass =
  "flex items-center gap-2 px-6 py-2.5 bg-th-button/40 text-th-text-primary font-bold text-sm rounded-full hover:bg-th-button/60 transition-colors duration-150 disabled:opacity-50 disabled:pointer-events-none";

/** Apart, so that only this text renders again with each step of a scan. */
function ScanProgress() {
  const { t } = useTranslation("library");
  const progress = useAtomValue(localScanProgressAtom);
  if (!progress?.read) return t("local.looking");
  return t("local.reading", { read: progress.read, found: progress.found });
}

function scannedAt(lastScan: number): string {
  const date = new Date(lastScan * 1000);
  const time = formatDate(date, { hour: "2-digit", minute: "2-digit" });
  if (date.toDateString() === new Date().toDateString())
    return i18n.t("library:local.scannedToday", { time });
  return i18n.t("library:local.scannedOn", {
    date: formatDate(date, { day: "numeric", month: "short" }),
    time,
  });
}

function Message({ title, children }: { title: string; children: ReactNode }) {
  return (
    <div className="px-8 py-16 text-center">
      <p className="text-th-text-primary font-semibold text-lg mb-2">{title}</p>
      <p className="text-th-text-muted text-sm">{children}</p>
    </div>
  );
}

function Looking() {
  return (
    <div className="px-8 py-16 text-center text-th-text-primary font-semibold text-lg">
      <ScanProgress />
    </div>
  );
}

/** The scan of a new folder reports a moment after the folder; a scan that
 *  failed never does. */
function NeverScanned() {
  const { t } = useTranslation("library");
  const [waited, setWaited] = useState(false);
  useEffect(() => {
    const timer = setTimeout(() => setWaited(true), SCAN_START_MS);
    return () => clearTimeout(timer);
  }, []);
  if (!waited) return <Looking />;
  return (
    <Message title={t("local.notScanned")}>{t("local.notScannedHint")}</Message>
  );
}

interface AlbumCardProps {
  album: LocalAlbum;
  onOpen: (albumId: number) => void;
  onPlay: (album: LocalAlbum) => void;
}

/** Every reload brings new album objects. */
const showsTheSame = (a: AlbumCardProps, b: AlbumCardProps) =>
  a.onOpen === b.onOpen &&
  a.onPlay === b.onPlay &&
  a.album.id === b.album.id &&
  a.album.title === b.album.title &&
  a.album.artist === b.album.artist &&
  a.album.cover === b.album.cover;

const AlbumCard = memo(function AlbumCard({
  album,
  onOpen,
  onPlay,
}: AlbumCardProps) {
  // The artist's text follows the app's language.
  useTranslation();
  return (
    <MediaCard
      item={album}
      subtitleOverride={localAlbumArtist(album)}
      imageOverride={
        <TidalImage
          src={getTidalImageUrl(album.cover, 320)}
          alt={album.title}
          className="w-full h-full"
        />
      }
      showFavorite={false}
      onClick={() => onOpen(album.id)}
      onPlay={(e) => {
        e.stopPropagation();
        onPlay(album);
      }}
    />
  );
}, showsTheSame);

function AlbumGrid({
  albums,
  songs,
}: {
  albums: LocalAlbum[];
  songs: Track[];
}) {
  const { navigateToLocalAlbum } = useNavigation();
  const playSource = usePlaySource();
  const [limit, setLimit] = useState(ALBUMS_PER_PAGE);
  const sentinelRef = useRef<HTMLDivElement>(null);
  const hasMore = albums.length > limit;
  const showMore = useCallback(() => setLimit((n) => n + ALBUMS_PER_PAGE), []);
  useRestoreLoader(showMore, hasMore);

  useEffect(() => {
    const sentinel = sentinelRef.current;
    if (!sentinel) return;
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries[0]?.isIntersecting) showMore();
      },
      { rootMargin: "600px" },
    );
    observer.observe(sentinel);
    return () => observer.disconnect();
    // A new observer per page reports a sentinel that is still in view.
  }, [limit, hasMore, showMore]);

  const songsRef = useRef(songs);
  useLayoutEffect(() => {
    songsRef.current = songs;
  }, [songs]);
  const play = useCallback(
    (album: LocalAlbum) =>
      void playSource(
        localAlbumPlayable(album, localAlbumSongs(songsRef.current, album.id)),
      ),
    [playSource],
  );

  return (
    <>
      <MediaGrid>
        {albums.slice(0, limit).map((album) => (
          <AlbumCard
            key={album.id}
            album={album}
            onOpen={navigateToLocalAlbum}
            onPlay={play}
          />
        ))}
      </MediaGrid>
      {hasMore && <div ref={sentinelRef} className="h-10" />}
    </>
  );
}

function NoFolders() {
  const { t } = useTranslation("library");
  return (
    <div className="h-full page-gradient flex items-center justify-center">
      <div className="flex flex-col items-center text-center px-8 py-16">
        <div className="w-[120px] h-[120px] mb-7 rounded-2xl bg-th-accent/15 text-th-accent flex items-center justify-center">
          <HardDrive size={52} />
        </div>
        <h1 className="text-2xl font-bold text-th-text-primary mb-3">
          {t("local.introTitle")}
        </h1>
        <p className="text-sm text-th-text-muted max-w-md mb-7">
          {t("local.introText")}
        </p>
        <AddFolderButton />
      </div>
    </div>
  );
}

export default function LocalPage() {
  const library = useAtomValue(localLibraryAtom);
  const [foldersOpen, setFoldersOpen] = useState(false);
  const openFolders = useCallback(() => setFoldersOpen(true), []);
  const closeFolders = useCallback(() => setFoldersOpen(false), []);

  if (!library) return <LocalNotLoaded type="favorites" />;
  if (library.folders.length === 0) {
    // Or it would open again with the next folder.
    if (foldersOpen) setFoldersOpen(false);
    return <NoFolders />;
  }
  return (
    <>
      <LocalMusic library={library} onOpenFolders={openFolders} />
      {foldersOpen && <LocalFoldersDialog onClose={closeFolders} />}
    </>
  );
}

function LocalMusic({
  library,
  onOpenFolders,
}: {
  library: LocalLibrary;
  onOpenFolders: () => void;
}) {
  const { t } = useTranslation(["library", "common"]);
  const { folders, songs: all, albums, lastScan } = library;
  const scanning = useAtomValue(localScanningAtom);
  const [sort, setSort] = useAtom(localSortAtom);
  const [tab, setTab] = useViewTab("songs", TABS);
  const [query, setQuery] = useState("");
  const { showToast } = useToast();
  const playSource = usePlaySource();

  const songs = useMemo(
    () => all.filter((t) => t.streamReady !== false),
    [all],
  );
  const unknownArtist = t("common:unknownArtist");
  const sorted = useMemo(
    () => sortLocalSongs(songs, sort, unknownArtist),
    [songs, sort, unknownArtist],
  );
  const shownSongs = useMemo(
    () => filterLocalSongs(sorted, query, unknownArtist),
    [sorted, query, unknownArtist],
  );
  const shownAlbums = useMemo(
    () => filterLocalAlbums(sortLocalAlbums(albums), query),
    [albums, query],
  );
  const ids = useMemo(() => new Set(songs.map((t) => t.id)), [songs]);
  const isListed = useCallback((t: Track) => ids.has(t.id), [ids]);

  const playSong = useCallback(
    (track: Track) =>
      void playSource({ meta: SOURCE, loaded: shownSongs }, { startAt: track }),
    [shownSongs, playSource],
  );
  const playShown = (shuffle: boolean) => {
    const loaded =
      tab === "songs" ? shownSongs : songsOfLocalAlbums(songs, shownAlbums);
    void playSource({ meta: SOURCE, loaded }, { shuffle });
  };

  const changeSort = useCallback(
    (column: string | null, direction: "ASC" | "DESC" | null) =>
      setSort(
        column && direction
          ? { column: column as LocalSort["column"], direction }
          : DEFAULT_LOCAL_SORT,
      ),
    [setSort],
  );

  const rescan = async () => {
    try {
      await scanLocalLibrary();
      showToast(t("local.scanStarted"));
    } catch {
      showToast(t("local.scanFailed"), "error");
    }
  };

  const hasSongs = songs.length > 0;
  const firstScan = !hasSongs && scanning;
  const shown = tab === "songs" ? shownSongs.length : shownAlbums.length;

  return (
    <div className="flex-1 page-gradient overflow-y-auto scrollbar-thin scrollbar-thumb-th-button scrollbar-track-transparent">
      <PageContainer>
        <div className="px-8 py-8 flex items-end gap-7">
          <div className="w-[232px] h-[232px] shrink-0 rounded-lg bg-th-accent/20 text-th-accent flex items-center justify-center">
            <HardDrive size={80} />
          </div>
          <div className="flex flex-col gap-2 pb-1 min-w-0">
            <span className="text-[12px] font-bold text-th-text-secondary uppercase tracking-widest">
              {t("local.eyebrow")}
            </span>
            <h1 className="text-[42px] font-extrabold text-th-text-primary leading-none tracking-tight">
              {t("common:local")}
            </h1>
            <div className="text-[12px] text-th-text-muted uppercase tracking-wide mt-2">
              {t("local.songCount", { count: songs.length })} ·{" "}
              {t("local.folderCount", { count: folders.length })}
              {!firstScan && (scanning || lastScan !== null) && " · "}
              {!firstScan &&
                (scanning ? (
                  <ScanProgress />
                ) : (
                  lastScan !== null && scannedAt(lastScan)
                ))}
            </div>
          </div>
        </div>

        <div className="px-8 py-5 flex items-center gap-3">
          {hasSongs && shown > 0 && (
            <>
              <SourcePlayButton
                sourceType={SOURCE.type}
                sourceId={SOURCE.id}
                onPlay={() => playShown(false)}
              />
              <button onClick={() => playShown(true)} className={buttonClass}>
                <Shuffle size={18} />
                {t("common:shufflePlay")}
              </button>
            </>
          )}
          <div className="ml-auto flex items-center gap-3">
            <button
              onClick={() => void rescan()}
              disabled={scanning}
              className={buttonClass}
            >
              <RefreshCw size={18} />
              {t("local.rescan")}
            </button>
            <button onClick={onOpenFolders} className={buttonClass}>
              <Folder size={18} />
              {t("local.folders")}
            </button>
          </div>
        </div>

        {firstScan ? (
          <Looking />
        ) : !hasSongs && lastScan === null ? (
          <NeverScanned />
        ) : !hasSongs && folders.every((f) => !f.connected) ? (
          <Message title={t("local.notConnected")}>
            {folders.length === 1
              ? t("local.notConnectedOne")
              : t("local.notConnectedSeveral")}
          </Message>
        ) : !hasSongs ? (
          <Message title={t("local.noSongs")}>{t("local.noSongsHint")}</Message>
        ) : (
          <>
            <div className="px-8 pb-4">
              <DebouncedFilterInput
                placeholder={
                  tab === "songs"
                    ? t("common:filterTracks")
                    : t("local.filterAlbums")
                }
                onChange={setQuery}
              />
            </div>
            <div className="px-8 pb-4 flex items-center gap-2">
              {TABS.map((id) => (
                <button
                  key={id}
                  onClick={() => setTab(id)}
                  aria-pressed={tab === id}
                  className={`px-4 py-1.5 rounded-full text-[13px] font-medium transition-colors duration-150 ${
                    tab === id
                      ? "bg-th-text-primary text-th-base"
                      : "bg-th-hl-med text-th-text-secondary hover:bg-th-inset"
                  }`}
                >
                  {id === "songs" ? t("local.songs") : t("common:media.albums")}
                </button>
              ))}
            </div>
            <div className="px-8 pb-8">
              {tab === "songs" ? (
                <TrackList
                  tracks={shownSongs}
                  onPlay={playSong}
                  local
                  showCover
                  context="favorites"
                  sortable
                  sortColumn={sort.column}
                  sortDirection={sort.direction}
                  onSort={changeSort}
                  defaultSortColumn="ARTIST"
                  virtualize
                  filtered={!!query.trim()}
                  inCollection={isListed}
                />
              ) : (
                <AlbumGrid albums={shownAlbums} songs={songs} />
              )}
              {shown === 0 &&
                (query.trim() ? (
                  <Message title={t("favorites.noMatches")}>
                    {tab === "songs"
                      ? t("local.noSongMatches", { query: query.trim() })
                      : t("local.noAlbumMatches", { query: query.trim() })}
                  </Message>
                ) : (
                  <Message title={t("local.noAlbums")}>
                    {t("local.noAlbumsHint")}
                  </Message>
                ))}
            </div>
          </>
        )}
      </PageContainer>
    </div>
  );
}
