import i18n from "../i18n";
import type { RadioOf } from "../types";

/** The heading of a radio, in the app's language. */
export function radioTitle({ kind, name }: RadioOf): string {
  return kind === "artist"
    ? i18n.t("common:radio.artistTitle", { artist: name })
    : i18n.t("common:radio.trackTitle", { track: name });
}

export function radioSubtitle({ artistName }: RadioOf): string | undefined {
  return artistName
    ? i18n.t("common:radio.basedOn", { artist: artistName })
    : undefined;
}
