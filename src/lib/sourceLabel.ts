import i18n from "../i18n";
import type { PlaybackSource } from "../types";
import { radioTitle } from "./radioLabel";

export type LabelledSource = Pick<
  PlaybackSource,
  "type" | "id" | "name" | "radioOf"
>;

const RECOMMENDED = ": Recommended";

/** The name of a play source in the app's language. The saved name is English,
 *  so the texts SONE wrote itself are recognized here; real names stay. */
export function sourceLabel({
  type,
  id,
  name,
  radioOf,
}: LabelledSource): string {
  if (radioOf) return radioTitle(radioOf);
  switch (type) {
    case "favorites":
      return id === "favorites-videos"
        ? i18n.t("common:lovedVideos")
        : i18n.t("common:lovedTracks");
    case "save-for-later":
      return i18n.t("common:saveForLater.page");
    case "local":
      return i18n.t("common:local");
    case "search":
      return i18n.t("player:source.search", { query: id });
    case "playlist-recs":
      return name.endsWith(RECOMMENDED)
        ? i18n.t("player:source.recommended", {
            playlist: sourceLabel({
              type: "playlist",
              id,
              name: name.slice(0, -RECOMMENDED.length),
            }),
          })
        : name;
    case "playlist":
      return name === "Playlist" ? i18n.t("common:media.playlist") : name;
    case "artist":
    case "artist-tracks":
      return name === "Artist" ? i18n.t("common:media.artist") : name;
    case "mix":
      return name === "Mix" ? i18n.t("common:media.mix") : name;
    case "radio":
      return name === "Track Radio" ? i18n.t("common:radio.trackRadio") : name;
    default:
      return name;
  }
}
