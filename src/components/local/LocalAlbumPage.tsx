import { Disc, Shuffle } from "lucide-react";
import { useCallback, useMemo } from "react";
import { useTranslation } from "react-i18next";
import { useAtomValue } from "jotai";
import { localLibraryAtom } from "../../atoms/local";
import { TrackSelectionProvider } from "../../contexts/TrackSelectionContext";
import { useNavigation } from "../../hooks/useNavigation";
import { usePlaySource } from "../../hooks/usePlaySource";
import i18n from "../../i18n";
import { formatMinutes } from "../../lib/localeFormat";
import {
  localAlbumArtist,
  localAlbumPlayable,
  localAlbumSongs,
} from "../../lib/localTracks";
import { getTidalImageUrl, type LocalAlbum, type Track } from "../../types";
import PageContainer from "../PageContainer";
import SourcePlayButton from "../SourcePlayButton";
import TidalImage from "../TidalImage";
import TrackList from "../TrackList";
import LocalNotLoaded from "./LocalNotLoaded";

const NO_SONGS: Track[] = [];

function describe(album: LocalAlbum, songs: Track[]): string {
  return [
    localAlbumArtist(album),
    album.year,
    i18n.t("common:count.songs", { count: songs.length }),
    formatMinutes(Math.max(1, Math.round(album.duration / 60))),
  ]
    .filter(Boolean)
    .join(" · ");
}

export default function LocalAlbumPage({ albumId }: { albumId: number }) {
  const { t } = useTranslation(["library", "common"]);
  const library = useAtomValue(localLibraryAtom);
  const { navigateToLocal } = useNavigation();
  const playSource = usePlaySource();

  const album = library?.albums.find((a) => a.id === albumId);
  const all = library?.songs ?? NO_SONGS;
  const songs = useMemo(
    () => localAlbumSongs(all, albumId).filter((t) => t.streamReady !== false),
    [all, albumId],
  );
  const isListed = useMemo(() => {
    const ids = new Set(songs.map((t) => t.id));
    return (track: Track) => ids.has(track.id);
  }, [songs]);
  const discs = useMemo(() => {
    const byNumber = new Map<number, Track[]>();
    for (const song of songs) {
      const disc = song.volumeNumber ?? 1;
      const sameDisc = byNumber.get(disc);
      if (sameDisc) sameDisc.push(song);
      else byNumber.set(disc, [song]);
    }
    return [...byNumber];
  }, [songs]);

  const play = useCallback(
    (opts?: { startAt?: Track; shuffle?: boolean }) => {
      if (album) void playSource(localAlbumPlayable(album, songs), opts);
    },
    [album, songs, playSource],
  );
  const playFrom = useCallback(
    (track: Track) => play({ startAt: track }),
    [play],
  );

  if (!library) return <LocalNotLoaded type="album" />;

  if (!album) {
    return (
      <div className="h-full page-gradient flex items-center justify-center">
        <div className="flex flex-col items-center gap-4 text-center px-8">
          <Disc size={48} className="text-th-text-disabled" />
          <p className="text-th-text-primary font-semibold text-lg">
            {t("local.albumGone")}
          </p>
          <button
            onClick={() => navigateToLocal()}
            className="mt-2 px-6 py-2 bg-th-accent text-th-on-accent rounded-full text-sm font-bold hover:brightness-110 transition-[filter] duration-150"
          >
            {t("local.goToLocal")}
          </button>
        </div>
      </div>
    );
  }

  return (
    <div className="flex-1 page-gradient overflow-y-auto scrollbar-thin scrollbar-thumb-th-button scrollbar-track-transparent">
      <PageContainer>
        <div className="px-8 py-8 flex items-end gap-7">
          <div className="relative w-[232px] h-[232px] shrink-0 rounded-lg overflow-hidden shadow-2xl bg-th-surface-hover">
            <TidalImage
              src={getTidalImageUrl(album.cover, 640)}
              alt={album.title}
              className="w-full h-full"
            />
          </div>
          <div className="flex flex-col gap-2 pb-1 min-w-0">
            <span className="text-[12px] font-bold text-th-text-secondary uppercase tracking-widest">
              {t("local.album")}
            </span>
            <h1 className="text-[42px] font-extrabold text-th-text-primary leading-none tracking-tight line-clamp-3">
              {album.title}
            </h1>
            <div className="text-[12px] text-th-text-muted uppercase tracking-wide mt-2">
              {describe(album, songs)}
            </div>
          </div>
        </div>

        <div className="px-8 py-5 flex items-center gap-3">
          <SourcePlayButton
            sourceType="local-album"
            sourceId={album.id}
            onPlay={() => play()}
          />
          <button
            onClick={() => play({ shuffle: true })}
            className="flex items-center gap-2 px-6 py-2.5 bg-th-button/40 text-th-text-primary font-bold text-sm rounded-full hover:bg-th-button/60 hover:scale-[1.03] transition-[transform,filter,background-color] duration-150"
          >
            <Shuffle size={18} />
            {t("common:shufflePlay")}
          </button>
        </div>

        <div className="px-8 pt-4 pb-8">
          {/* The same for one disc: a scan can add the second one. */}
          <TrackSelectionProvider scopeId={`local-album:${albumId}`}>
            {discs.map(([disc, tracks], i) => (
              <div key={disc}>
                {discs.length > 1 && (
                  <h3
                    className={`text-md font-semibold text-th-text-primary mb-2 ${i > 0 ? "mt-6" : ""}`}
                  >
                    {t("local.disc", { number: disc })}
                  </h3>
                )}
                <TrackList
                  tracks={tracks}
                  onPlay={playFrom}
                  local
                  showAlbum={false}
                  showCover={false}
                  context="album"
                  listId={`disc-${disc}`}
                  inCollection={isListed}
                />
              </div>
            ))}
          </TrackSelectionProvider>
        </div>
      </PageContainer>
    </div>
  );
}
