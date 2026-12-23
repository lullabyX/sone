import { useCallback } from "react";
import { useAtomValue } from "jotai";
import { useTranslation } from "react-i18next";
import { getProfile } from "../../api/tidal";
import { authTokensAtom } from "../../atoms/auth";
import { formatCompact } from "../../lib/localeFormat";
import { pickProfileAvatarHref } from "../ProfilePage";
import { useTvInitialFocus } from "./TvNavContext";
import { TvError, TvHeader, TvRow, TvSpinner } from "./TvParts";
import { useTvLoader } from "./useTvLoader";

/** The signed-in user's profile. Editing, sharing and social links stay on
 *  the desktop: they need a keyboard, an upload, the clipboard or a browser. */
export default function TvProfileScreen() {
  const { t } = useTranslation();
  const userId = useAtomValue(authTokensAtom)?.user_id;
  if (userId == null) {
    return (
      <p className="px-[3rem] pt-[2.5rem] text-[1rem] text-th-text-secondary">
        {t("notSignedIn")}
      </p>
    );
  }
  return <ProfileBody userId={userId} />;
}

function ProfileBody({ userId }: { userId: number }) {
  const { t } = useTranslation(["tv", "common", "library"]);
  const { data, error, retry } = useTvLoader(
    useCallback(() => getProfile(userId), [userId]),
    t("profile.loadFailed"),
  );

  useTvInitialFocus(data !== null || error !== null);

  if (error) return <TvError message={error} onRetry={retry} />;
  if (!data) return <TvSpinner screen />;

  const { name, handle, bio, fanCount, pictureFiles, publicPlaylists } = data;
  const fans =
    typeof fanCount === "number"
      ? t("common:count.fans", {
          count: fanCount,
          formatted: formatCompact(fanCount),
        })
      : null;

  return (
    <div className="pb-[3rem]">
      <TvHeader
        round
        kicker={t("profile.label")}
        title={name}
        subtitle={[handle && "@" + handle, fans].filter(Boolean).join(" · ")}
        image={pickProfileAvatarHref(pictureFiles) ?? undefined}
      />
      {bio && (
        <p className="text-[0.9rem] text-th-text-secondary line-clamp-4 px-[3rem] mb-[1.5rem]">
          {bio}
        </p>
      )}
      <TvRow
        title={t("library:profile.publicPlaylists")}
        entries={publicPlaylists.map((p) => ({
          key: p.id,
          title: p.title,
          subtitle: p.numberOfTracks
            ? t("common:count.tracks", { count: p.numberOfTracks })
            : "",
          image: p.coverUrl ?? "",
          action: {
            kind: "open",
            view: {
              type: "playlist",
              uuid: p.id,
              title: p.title,
              image: p.coverUrl,
            },
          },
        }))}
      />
    </div>
  );
}
