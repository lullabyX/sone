import {
  Music,
  Shuffle,
  Heart,
  MoreHorizontal,
  Radio,
  Share,
} from "lucide-react";
import { useEffect, useState } from "react";
import { useAtomValue } from "jotai";
import { useTranslation } from "react-i18next";
import SourcePlayButton from "./SourcePlayButton";
import { pagesVersionAtom } from "../atoms/language";
import { usePlaySource } from "../hooks/usePlaySource";
import { useFavorites } from "../hooks/useFavorites";
import i18n from "../i18n";
import { getMixItems } from "../api/tidal";
import { getApiStatus, safeErrorMessage } from "../lib/errorUtils";
import { radioSubtitle, radioTitle } from "../lib/radioLabel";
import type { PlayableSource } from "../lib/trackSources";
import NotFoundPage from "./NotFoundPage";
import {
  type Track,
  type MediaItemType,
  type RadioOf,
  getTidalArtistImageUrl,
} from "../types";
import TrackList from "./TrackList";
import MediaContextMenu from "./MediaContextMenu";
import PageContainer from "./PageContainer";
import CoverBanner from "./CoverBanner";
import { DetailPageSkeleton } from "./PageSkeleton";
import { useToast } from "../contexts/ToastContext";
import { getShareUrl, formatTotalDuration } from "../utils/itemHelpers";
import { TrackArtists } from "./TrackArtists";

interface MixPageProps {
  mixId: string;
  mixInfo?: {
    title: string;
    image?: string;
    subtitle?: string;
    mixType?: string;
    radioOf?: RadioOf;
    artistId?: number;
    artistName?: string;
    artistPicture?: string;
  };
  onBack: () => void;
}

export default function MixPage({ mixId, mixInfo, onBack }: MixPageProps) {
  const { t } = useTranslation(["library", "common"]);
  const playSource = usePlaySource();
  const { showToast } = useToast();

  const [tracks, setTracks] = useState<Track[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [notFound, setNotFound] = useState(false);
  const [mixType, setMixType] = useState<string | null>(
    mixInfo?.mixType ?? null,
  );
  const [fetchedTitle, setFetchedTitle] = useState<string | null>(null);
  const [fetchedSubtitle, setFetchedSubtitle] = useState<string | null>(null);
  const [fetchedImage, setFetchedImage] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;

    const loadMix = async () => {
      setLoading(true);
      setError(null);
      setNotFound(false);

      try {
        const result = await getMixItems(mixId, { parallel: true });
        if (!cancelled) {
          setTracks(result.tracks);
          if (result.mixType) setMixType(result.mixType);
          if (result.title) setFetchedTitle(result.title);
          if (result.subtitle) setFetchedSubtitle(result.subtitle);
          if (result.image) setFetchedImage(result.image);
        }
      } catch (err: any) {
        if (!cancelled) {
          console.error("Failed to load mix:", err);
          if (getApiStatus(err) === 404) {
            setNotFound(true);
          } else {
            setError(
              safeErrorMessage(err, i18n.t("library:mix.loadFailedDetail")),
            );
          }
        }
      } finally {
        if (!cancelled) {
          setLoading(false);
        }
      }
    };

    loadMix();

    return () => {
      cancelled = true;
    };
  }, [mixId]);

  const isTrackRadio = mixType === "TRACK_MIX";

  const radioOf = mixInfo?.radioOf;
  // After a language switch, what the opened card said may be in the old one.
  const preferFetched = useAtomValue(pagesVersionAtom) > 0 && !radioOf;
  const title =
    (preferFetched && fetchedTitle) || mixInfo?.title || fetchedTitle;
  const subtitle =
    (preferFetched && fetchedSubtitle) || mixInfo?.subtitle || fetchedSubtitle;
  const storedName = title || "Mix";
  const displayTitle = radioOf
    ? radioTitle(radioOf)
    : title || t("common:media.mix");
  const displaySubtitle = radioOf
    ? radioSubtitle(radioOf) || fetchedSubtitle
    : subtitle;
  const displayImage = mixInfo?.image || fetchedImage;

  const mixMeta = {
    type: isTrackRadio ? "radio" : "mix",
    id: mixId,
    name: title || (isTrackRadio ? "Track Radio" : "Mix"),
    image: displayImage || undefined,
    subtitle: subtitle || undefined,
    mixType: mixInfo?.mixType ?? mixType ?? undefined,
    radioOf,
  };
  const mixPlayable = (): PlayableSource => ({ meta: mixMeta, loaded: tracks });

  const handlePlayTrack = (track: Track, _index: number) => {
    void playSource(mixPlayable(), { startAt: track });
  };
  const handlePlayAll = () => {
    void playSource(mixPlayable());
  };
  const handleShuffle = () => {
    void playSource(mixPlayable(), { shuffle: true });
  };

  // Favorite state
  const { favoriteMixIds, addFavoriteMix, removeFavoriteMix } = useFavorites();
  const mixFavorited = favoriteMixIds.has(mixId);

  const handleToggleFavorite = async () => {
    try {
      if (mixFavorited) {
        await removeFavoriteMix(mixId);
      } else {
        await addFavoriteMix(mixId, {
          id: mixId,
          title: storedName,
          subTitle: subtitle || "",
          mixType: mixType ?? undefined,
          images: displayImage
            ? { SMALL: { url: displayImage }, MEDIUM: { url: displayImage } }
            : undefined,
        });
      }
    } catch (err) {
      console.error("Failed to toggle mix favorite:", err);
    }
  };

  // Context menu
  const [contextMenu, setContextMenu] = useState<{
    x: number;
    y: number;
  } | null>(null);

  const seedArtist =
    mixInfo?.artistId != null
      ? {
          id: mixInfo.artistId,
          name: mixInfo.artistName ?? "",
          picture: mixInfo.artistPicture,
        }
      : (tracks[0]?.artists?.[0] ?? tracks[0]?.artist);

  const totalDuration = tracks.reduce((sum, t) => sum + (t.duration || 0), 0);

  const mixMediaItem: MediaItemType = {
    type: "mix",
    mixId,
    title: storedName,
    image: displayImage ?? undefined,
    subtitle: subtitle ?? undefined,
    radioOf,
  };

  const handleShare = async () => {
    try {
      await navigator.clipboard.writeText(getShareUrl(mixMediaItem));
      showToast(t("common:shareLinkCopied"));
    } catch {
      showToast(t("common:shareLinkFailed"), "error");
    }
  };

  if (notFound) {
    return <NotFoundPage />;
  }

  if (loading) {
    return <DetailPageSkeleton type="mix" />;
  }

  if (error) {
    return (
      <div className="flex-1 page-gradient flex items-center justify-center">
        <div className="flex flex-col items-center gap-4 text-center px-8">
          {isTrackRadio ? (
            <Radio size={48} className="text-th-text-disabled" />
          ) : (
            <Music size={48} className="text-th-text-disabled" />
          )}
          <p className="text-th-text-primary font-semibold text-lg">
            {isTrackRadio ? t("mix.radioLoadFailed") : t("mix.loadFailed")}
          </p>
          <p className="text-th-text-muted text-sm max-w-md">{error}</p>
          <button
            onClick={onBack}
            className="mt-2 px-6 py-2 bg-th-text-primary text-th-base rounded-full text-sm font-bold hover:scale-105 transition-transform"
          >
            {t("common:goBack")}
          </button>
        </div>
      </div>
    );
  }

  return (
    <div className="flex-1 page-gradient overflow-y-auto scrollbar-thin scrollbar-thumb-th-button scrollbar-track-transparent">
      <div className="relative">
        <CoverBanner src={displayImage || undefined} />
        <PageContainer>
          <div className="px-8 pb-8 pt-8 flex items-end gap-7 relative z-10">
            <div className="relative shrink-0 cover-glow">
              <div className="w-[232px] h-[232px] rounded-lg overflow-hidden bg-th-surface-hover flex items-center justify-center relative">
                {displayImage ? (
                  <>
                    <img
                      src={displayImage}
                      alt={displayTitle}
                      className="w-full h-full object-cover"
                      onError={(e) => {
                        (e.target as HTMLImageElement).style.display = "none";
                      }}
                    />
                    {isTrackRadio && (
                      <div className="absolute inset-0 bg-black/30 flex items-center justify-center">
                        <Radio size={64} className="text-white/80" />
                      </div>
                    )}
                  </>
                ) : isTrackRadio ? (
                  <Radio size={56} className="text-th-accent" />
                ) : (
                  <Music size={56} className="text-th-text-faint" />
                )}
              </div>
            </div>
            <div className="flex flex-col gap-2 pb-1 min-w-0">
              <span className="text-[12px] font-bold text-th-text-secondary uppercase tracking-widest">
                {isTrackRadio
                  ? t("common:radio.trackRadio")
                  : t("common:media.mix")}
              </span>
              <h1 className="text-[42px] font-extrabold text-th-text-primary leading-tight tracking-tight line-clamp-2 wrap-break-word">
                {displayTitle}
              </h1>
              {isTrackRadio && seedArtist?.id ? (
                <div className="flex items-center gap-2 mt-2 min-w-0 text-[14px]">
                  {seedArtist.picture && (
                    <img
                      src={getTidalArtistImageUrl(seedArtist.picture, 160)}
                      alt=""
                      className="w-6 h-6 rounded-full object-cover shrink-0 bg-th-surface-hover"
                    />
                  )}
                  <span className="text-th-text-primary font-semibold truncate">
                    <TrackArtists
                      artist={seedArtist}
                      className="hover:underline cursor-pointer"
                      fallback={seedArtist.name}
                    />
                  </span>
                </div>
              ) : (
                displaySubtitle && (
                  <p className="text-[14px] text-th-text-muted mt-2 line-clamp-2 max-w-[800px]">
                    {displaySubtitle}
                  </p>
                )
              )}
              <div className="text-[12px] text-th-text-muted uppercase tracking-wide mt-2">
                <span>
                  {t("common:count.tracks", { count: tracks.length })}
                </span>
                {totalDuration > 0 && (
                  <span> ({formatTotalDuration(totalDuration)})</span>
                )}
              </div>
            </div>
          </div>

          {/* Play Controls */}
          <div className="px-8 py-5 flex items-center justify-between relative z-10">
            {/* Left — Play & Shuffle buttons */}
            <div className="flex items-center gap-3">
              <SourcePlayButton
                sourceType={mixMeta.type}
                sourceId={mixId}
                onPlay={handlePlayAll}
              />
              <button
                onClick={handleShuffle}
                className="flex items-center gap-2 px-6 py-2.5 bg-th-button/40 text-th-text-primary font-bold text-sm rounded-full hover:bg-th-button/60 hover:scale-[1.03] transition-[transform,filter,background-color] duration-150"
              >
                <Shuffle size={18} />
                {t("common:shufflePlay")}
              </button>
            </div>
            {/* Right — labelled action buttons */}
            <div className="flex items-end gap-6 relative">
              <button
                onClick={handleToggleFavorite}
                className={`flex flex-col items-center gap-1.5 transition-colors ${
                  mixFavorited
                    ? "text-th-accent hover:brightness-110"
                    : "text-th-text-muted hover:text-th-text-primary"
                }`}
                title={
                  mixFavorited
                    ? t("common:removeFromFavorites")
                    : t("common:addToFavorites")
                }
                aria-label={
                  mixFavorited ? t("mix.unfavorite") : t("mix.favorite")
                }
              >
                <Heart
                  size={22}
                  fill={mixFavorited ? "currentColor" : "none"}
                  strokeWidth={mixFavorited ? 0 : 2}
                />
                <span className="text-[11px] font-medium">
                  {mixFavorited ? t("mix.added") : t("action.add")}
                </span>
              </button>

              <button
                onClick={handleShare}
                className="flex flex-col items-center gap-1.5 text-th-text-muted hover:text-th-text-primary transition-colors"
                title={t("action.copyShareLink")}
                aria-label={t("mix.share")}
              >
                <Share size={22} />
                <span className="text-[11px] font-medium">
                  {t("common:share")}
                </span>
              </button>

              <button
                onClick={(e) => {
                  e.stopPropagation();
                  setContextMenu({ x: e.clientX, y: e.clientY });
                }}
                className="flex flex-col items-center gap-1.5 text-th-text-muted hover:text-th-text-primary transition-colors"
                title={t("common:moreOptions")}
                aria-label={t("common:moreOptions")}
              >
                <MoreHorizontal size={22} />
                <span className="text-[11px] font-medium">
                  {t("action.more")}
                </span>
              </button>

              {contextMenu && (
                <MediaContextMenu
                  cursorPosition={contextMenu}
                  item={mixMediaItem}
                  onClose={() => setContextMenu(null)}
                />
              )}
            </div>
          </div>
        </PageContainer>
      </div>

      <PageContainer>
        <div className="px-8 pb-8">
          <TrackList
            tracks={tracks}
            onPlay={handlePlayTrack}
            showDateAdded={false}
            showArtist={true}
            showAlbum={true}
            showCover={true}
            context="playlist"
          />

          {tracks.length === 0 && (
            <div className="py-16 text-center">
              {isTrackRadio ? (
                <Radio
                  size={48}
                  className="text-th-text-disabled mx-auto mb-4"
                />
              ) : (
                <Music
                  size={48}
                  className="text-th-text-disabled mx-auto mb-4"
                />
              )}
              <p className="text-th-text-primary font-semibold text-lg mb-2">
                {isTrackRadio ? t("mix.radioEmpty") : t("mix.empty")}
              </p>
              <p className="text-th-text-muted text-sm">
                {isTrackRadio ? t("mix.radioEmptyHint") : t("mix.emptyHint")}
              </p>
              <button
                onClick={onBack}
                className="mt-4 px-6 py-2 bg-th-text-primary text-th-base rounded-full text-sm font-bold hover:scale-105 transition-transform"
              >
                {t("common:goBack")}
              </button>
            </div>
          )}
        </div>
      </PageContainer>
    </div>
  );
}
