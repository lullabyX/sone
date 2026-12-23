import { useToast } from "../../contexts/ToastContext";
import { useFavorites } from "../../hooks/useFavorites";
import i18n from "../../i18n";
import type { Track } from "../../types";

/** Whether the track (or video) is in the collection, and its like toggle:
 *  Loved Tracks for a track, the collection for a video. `label` is in the
 *  language of the render, so the component needs `useTranslation`. */
export function useTvLike(track: Track) {
  const fav = useFavorites();
  const { showToast } = useToast();
  const isVideo = track.itemType === "video";
  const liked = isVideo
    ? fav.favoriteVideoIds.has(track.id)
    : fav.favoriteTrackIds.has(track.id);
  const label = isVideo
    ? liked
      ? i18n.t("tv:collection.remove")
      : i18n.t("tv:collection.add")
    : liked
      ? i18n.t("common:removeFromLovedTracks")
      : i18n.t("common:addToLovedTracks");
  const toggle = () => {
    const run = isVideo
      ? liked
        ? fav.removeFavoriteVideo(track.id)
        : fav.addFavoriteVideo(track.id)
      : liked
        ? fav.removeFavoriteTrack(track.id)
        : fav.addFavoriteTrack(track.id, track);
    void Promise.resolve(run).catch(() =>
      showToast(
        isVideo
          ? i18n.t("tv:collection.updateFailed")
          : i18n.t("tv:lovedTracksFailed"),
        "error",
      ),
    );
  };
  return { liked, label, toggle };
}
