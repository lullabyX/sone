import { User, Share, Pencil, ChevronLeft, ChevronRight } from "lucide-react";
import {
  useEffect,
  useState,
  useRef,
  useCallback,
  type ReactNode,
} from "react";
import { useStore } from "jotai";
import { useTranslation } from "react-i18next";
import { authTokensAtom, currentUserAvatarAtom } from "../atoms/auth";
import { useNavigation } from "../hooks/useNavigation";
import { useToast } from "../contexts/ToastContext";
import i18n from "../i18n";
import { getProfile, deleteProfilePicture } from "../api/tidal";
import { getApiStatus, safeErrorMessage } from "../lib/errorUtils";
import { formatCompact } from "../lib/localeFormat";
import type { Profile, ProfileArtFile, ProfilePlaylist } from "../types";
import NotFoundPage from "./NotFoundPage";
import { fetchCachedImageUrl } from "./TidalImage";
import TidalImage from "./TidalImage";
import BioText from "./BioText";
import MediaCard from "./MediaCard";
import PageContainer from "./PageContainer";
import { ProfilePageSkeleton } from "./PageSkeleton";
import ProfileEditModal from "./ProfileEditModal";
import SocialLinks from "./SocialLinks";
import { cardScrollRef } from "../lib/containerColumns";

/**
 * Pick the hero photo href from a profile's pictureFiles. The backend sorts
 * these desc by width ([1280, 640, 320]); the hrefs are already full URLs.
 * Prefer the smallest entry that is >= 640 (a sensible hero size), falling back
 * to the widest available, then to the first entry when widths are unknown.
 */
export function pickProfileHeroImage(files: ProfileArtFile[]): string | null {
  if (files.length === 0) return null;
  const withWidth = files.filter((f) => typeof f.width === "number");
  if (withWidth.length === 0) return files[0].href;
  const atLeast640 = withWidth
    .filter((f) => (f.width as number) >= 640)
    .sort((a, b) => (a.width as number) - (b.width as number));
  if (atLeast640.length > 0) return atLeast640[0].href;
  const widest = withWidth.reduce((a, b) =>
    (a.width as number) >= (b.width as number) ? a : b,
  );
  return widest.href;
}

/**
 * Pick the avatar href from a profile's pictureFiles. TIDAL returns both 1:1
 * and 16:9 renditions, so the round avatar must use a SQUARE one. Prefer
 * squares; the list is sorted desc by width, so the last square is the smallest
 * (cheapest for a tiny avatar). Fall back to the smallest overall only when no
 * square rendition is available (e.g. width/height metadata missing). The hrefs
 * are already full URLs.
 */
export function pickProfileAvatarHref(files: ProfileArtFile[]): string | null {
  if (files.length === 0) return null;
  const squares = files.filter(
    (f) => typeof f.width === "number" && f.width === f.height,
  );
  const pool = squares.length > 0 ? squares : files;
  return pool[pool.length - 1]?.href ?? null;
}

/**
 * Whether to offer the "Add bio" affordance: only on the own profile
 * (artistId present, the same gate as the Edit button) when the bio is empty.
 */
export function shouldShowAddBio(
  bio: string | null | undefined,
  artistId: number | null | undefined,
): boolean {
  return !bio && artistId != null;
}

function HeaderAction({
  icon,
  label,
  onClick,
}: {
  icon: ReactNode;
  label: string;
  onClick: (e: React.MouseEvent) => void;
}) {
  return (
    <button
      onClick={onClick}
      title={label}
      className="flex flex-col items-center gap-1.5 text-th-text-secondary hover:text-th-text-primary transition-colors"
    >
      {icon}
      <span className="text-[11px] font-semibold">{label}</span>
    </button>
  );
}

function PlaylistsSection({
  playlists,
  subtitle,
}: {
  playlists: ProfilePlaylist[];
  subtitle: string;
}) {
  const { t } = useTranslation(["library", "common"]);
  const { navigateToPlaylist, navigateToProfilePlaylists } = useNavigation();
  const scrollRef = useRef<HTMLDivElement>(null);
  const [canScrollLeft, setCanScrollLeft] = useState(false);
  const [canScrollRight, setCanScrollRight] = useState(true);

  const handleScroll = useCallback(() => {
    const el = scrollRef.current;
    if (!el) return;
    setCanScrollLeft(el.scrollLeft > 10);
    setCanScrollRight(el.scrollLeft < el.scrollWidth - el.clientWidth - 10);
  }, []);

  const scroll = useCallback((direction: "left" | "right") => {
    const el = scrollRef.current;
    if (!el) return;
    const amount = el.clientWidth + 16;
    el.scrollBy({
      left: direction === "left" ? -amount : amount,
      behavior: "smooth",
    });
  }, []);

  return (
    <div className="px-8 pb-8">
      <div className="flex items-center justify-between mb-4">
        <h2 className="text-[22px] font-bold text-th-text-primary tracking-tight">
          {t("profile.publicPlaylists")}
        </h2>
        <div className="flex items-center gap-2">
          <button
            onClick={() => scroll("left")}
            disabled={!canScrollLeft}
            className={`w-8 h-8 rounded-full flex items-center justify-center transition-colors ${
              canScrollLeft
                ? "bg-th-inset hover:bg-th-inset-hover text-th-text-primary"
                : "text-th-text-disabled cursor-default"
            }`}
          >
            <ChevronLeft size={18} />
          </button>
          <button
            onClick={() => scroll("right")}
            disabled={!canScrollRight}
            className={`w-8 h-8 rounded-full flex items-center justify-center transition-colors ${
              canScrollRight
                ? "bg-th-inset hover:bg-th-inset-hover text-th-text-primary"
                : "text-th-text-disabled cursor-default"
            }`}
          >
            <ChevronRight size={18} />
          </button>
          <button
            onClick={() => navigateToProfilePlaylists(playlists, subtitle)}
            className="px-3 py-1.5 text-[13px] font-bold text-th-text-muted hover:text-th-text-primary transition-colors"
          >
            {t("common:viewAll")}
          </button>
        </div>
      </div>

      <div className="card-scroll" ref={cardScrollRef}>
        <div
          ref={scrollRef}
          onScroll={handleScroll}
          className="card-scroll-track pb-2"
        >
          {playlists.map((pl) => (
            <MediaCard
              key={pl.id}
              item={{ title: pl.title, subTitle: subtitle }}
              titleOverride={pl.title}
              showPlayButton={false}
              widthClass="card-scroll-item"
              imageOverride={
                <TidalImage
                  src={pl.coverUrl}
                  alt={pl.title}
                  type="playlist"
                  className="w-full h-full"
                />
              }
              onClick={() =>
                navigateToPlaylist(pl.id, {
                  title: pl.title,
                  image: pl.coverUrl,
                  creatorName: subtitle,
                  numberOfTracks: pl.numberOfTracks,
                })
              }
            />
          ))}
        </div>
      </div>
    </div>
  );
}

interface ProfilePageProps {
  onBack: () => void;
}

export default function ProfilePage({ onBack }: ProfilePageProps) {
  const { t } = useTranslation(["library", "common"]);
  const store = useStore();
  const { navigateToArtist } = useNavigation();
  const { showToast } = useToast();

  const userId = store.get(authTokensAtom)?.user_id ?? null;

  const [profile, setProfile] = useState<Profile | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [notFound, setNotFound] = useState(false);
  const [heroBlob, setHeroBlob] = useState<string | null>(null);
  const [editOpen, setEditOpen] = useState(false);

  useEffect(() => {
    if (userId == null) {
      setLoading(false);
      return;
    }

    let cancelled = false;
    const load = async () => {
      setLoading(true);
      setError(null);
      setNotFound(false);
      try {
        const data = await getProfile(userId);
        if (!cancelled) setProfile(data);
      } catch (err: unknown) {
        if (!cancelled) {
          console.error("Failed to load profile:", err);
          if (getApiStatus(err) === 404) {
            setNotFound(true);
          } else {
            setError(
              safeErrorMessage(err, i18n.t("library:profile.loadFailedDetail")),
            );
          }
        }
      } finally {
        if (!cancelled) setLoading(false);
      }
    };

    load();
    return () => {
      cancelled = true;
    };
  }, [userId]);

  const reloadProfile = async () => {
    if (userId == null) return;
    try {
      const data = await getProfile(userId);
      setProfile(data);
      store.set(
        currentUserAvatarAtom,
        pickProfileAvatarHref(data.pictureFiles),
      );
    } catch (err) {
      console.error("Failed to reload profile:", err);
    }
  };

  const heroHref = profile ? pickProfileHeroImage(profile.pictureFiles) : null;

  useEffect(() => {
    setHeroBlob(null);
    if (!heroHref) return;
    let cancelled = false;
    fetchCachedImageUrl(heroHref)
      .then((b) => {
        if (!cancelled) setHeroBlob(b);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [heroHref]);

  if (userId == null) {
    return (
      <div className="flex-1 page-gradient flex items-center justify-center">
        <div className="flex flex-col items-center gap-4 text-center px-8">
          <User size={48} className="text-th-text-disabled" />
          <p className="text-th-text-primary font-semibold text-lg">
            {t("common:notSignedIn")}
          </p>
          <p className="text-th-text-muted text-sm max-w-md">
            {t("profile.signIn")}
          </p>
        </div>
      </div>
    );
  }

  if (loading) {
    return <ProfilePageSkeleton />;
  }

  if (notFound) {
    return <NotFoundPage />;
  }

  if (error || !profile) {
    return (
      <div className="flex-1 page-gradient flex items-center justify-center">
        <div className="flex flex-col items-center gap-4 text-center px-8">
          <User size={48} className="text-th-text-disabled" />
          <p className="text-th-text-primary font-semibold text-lg">
            {t("profile.loadFailed")}
          </p>
          <p className="text-th-text-muted text-sm max-w-md">
            {error ?? t("profile.unavailable")}
          </p>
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

  const { name, handle, bio, fanCount, publicPlaylists, artistId } = profile;
  const fansLabel =
    typeof fanCount === "number"
      ? t("common:count.fans", {
          count: fanCount,
          formatted: formatCompact(fanCount),
        })
      : null;
  const metaParts = [handle ? `@${handle}` : null, fansLabel].filter(Boolean);

  const handleShare = async () => {
    if (artistId == null) return;
    try {
      // The artist/profile share URL works regardless of whether a @handle is set.
      await navigator.clipboard.writeText(
        `https://tidal.com/artist/${artistId}/u`,
      );
      showToast(t("common:shareLinkCopied"));
    } catch {
      showToast(t("action.shareLinkFailed"));
    }
  };

  // The hero photo, tiled to fill the banner width. Reused for a sharp base
  // layer and a blurred copy so only the bottom frosts (see the hero below).
  const heroTiles = heroBlob
    ? [0, 1, 2, 3, 4, 5, 6].map((i) => (
        <img
          key={i}
          src={heroBlob}
          alt=""
          draggable={false}
          className={`h-full w-auto shrink-0 select-none object-cover ${
            i === 3 ? "" : "opacity-40"
          }`}
        />
      ))
    : null;

  return (
    <div className="flex-1 page-gradient overflow-y-auto scrollbar-thin scrollbar-thumb-th-button scrollbar-track-transparent">
      {/* Profile hero — sharp photo up top, real filter-blur frost at the bottom */}
      <div className="relative w-full h-[480px] overflow-hidden flex items-end mb-8">
        {heroBlob && (
          <>
            <div className="absolute inset-0 flex justify-center overflow-hidden">
              {heroTiles}
            </div>
            {/* Blurred copy revealed only toward the bottom. Uses a real CSS
                filter blur (WebKitGTK renders this; backdrop-filter it does not). */}
            <div
              aria-hidden
              className="absolute inset-0 flex justify-center overflow-hidden blur-3xl scale-110 pointer-events-none"
              style={{
                maskImage:
                  "linear-gradient(to bottom, transparent 0%, transparent 35%, #000 80%)",
                WebkitMaskImage:
                  "linear-gradient(to bottom, transparent 0%, transparent 35%, #000 80%)",
              }}
            >
              {heroTiles}
            </div>
          </>
        )}
        {/* Theme-aware vignette — fade the photo into the theme base on every
            edge (works in light + dark): top lightly, bottom fully (melts into
            the page), strongest on the left for name legibility. */}
        <div className="absolute inset-0 pointer-events-none bg-gradient-to-b from-th-base/50 via-transparent to-th-base" />
        <div className="absolute inset-0 pointer-events-none bg-gradient-to-r from-th-base/85 via-transparent to-th-base/55" />

        {/* Foreground content */}
        <PageContainer className="relative z-10 w-full">
          <div className="px-8 pb-6">
            <div className="max-w-[820px] min-w-0">
              <h1 className="text-[56px] font-extrabold text-th-text-primary leading-[1.1] tracking-tight line-clamp-2 pb-1">
                {name}
              </h1>
              {metaParts.length > 0 && (
                <p className="mt-4 text-[14px] font-bold text-th-text-secondary">
                  {metaParts.join(" · ")}
                </p>
              )}
              {bio && (
                <div className="mt-3">
                  <BioText
                    bio={bio}
                    onArtistClick={(id, n) => navigateToArtist(id, { name: n })}
                    className="text-th-text/80 font-semibold line-clamp-3"
                  />
                </div>
              )}
              {shouldShowAddBio(bio, profile.artistId) && (
                <button
                  onClick={() => setEditOpen(true)}
                  className="mt-3 inline-flex items-center px-4 py-1.5 rounded-full border border-dashed border-th-text-secondary text-[13px] font-semibold text-th-text-primary hover:bg-th-button/60 hover:border-th-text-primary hover:scale-[1.03] transition-[transform,background-color,border-color,color] duration-150"
                >
                  {t("profile.addBio")}
                </button>
              )}
            </div>

            <div className="mt-6 flex items-center gap-7">
              {profile.artistId != null && (
                <HeaderAction
                  icon={<Pencil size={22} />}
                  label={t("profile.edit")}
                  onClick={() => setEditOpen(true)}
                />
              )}
              {artistId != null && (
                <HeaderAction
                  icon={<Share size={22} />}
                  label={t("common:share")}
                  onClick={handleShare}
                />
              )}
            </div>
          </div>
        </PageContainer>
      </div>

      <PageContainer>
        {publicPlaylists.length > 0 && (
          <PlaylistsSection playlists={publicPlaylists} subtitle={name} />
        )}
        <SocialLinks links={profile.externalLinks} />
      </PageContainer>

      {editOpen && (
        <ProfileEditModal
          profile={profile}
          open={editOpen}
          onClose={() => setEditOpen(false)}
          onSaved={reloadProfile}
          onDeletePicture={async () => {
            if (profile.artistId == null) return;
            try {
              await deleteProfilePicture(profile.artistId);
              showToast(t("profile.pictureRemoved"));
              reloadProfile();
            } catch (err) {
              showToast(
                safeErrorMessage(err, t("profile.pictureRemoveFailed")),
                "error",
              );
            }
          }}
        />
      )}
    </div>
  );
}
