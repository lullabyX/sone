import { invoke } from "@tauri-apps/api/core";
import type { LocalLibrary, Track } from "../types";

/** The backend's name for a song without an artist tag. Left out, so each view
 *  shows its own text for a missing artist, in the app's language. */
const UNKNOWN_ARTIST = "Unknown artist";

export function withoutUnknownArtist(songs: Track[]): Track[] {
  for (const song of songs)
    if (song.artist?.name === UNKNOWN_ARTIST) delete song.artist;
  return songs;
}

export const getLocalLibrary = async () => {
  const library = await invoke<LocalLibrary>("get_local_library");
  withoutUnknownArtist(library.songs);
  return library;
};
export const getLocalTracks = async (trackIds: number[]) =>
  withoutUnknownArtist(await invoke<Track[]>("get_local_tracks", { trackIds }));
/** The texts of the folder dialog, which the backend opens. */
interface PickerLabels {
  title: string;
  accept: string;
  cancel: string;
}

/** False when the user cancelled. */
export const pickLocalFolder = (labels: PickerLabels) =>
  invoke<boolean>("pick_local_folder", { labels });
export const removeLocalFolder = (folderId: number) =>
  invoke<void>("remove_local_folder", { folderId });
export const scanLocalLibrary = () => invoke<void>("scan_local_library");
export const showLocalSong = (trackId: number) =>
  invoke<void>("show_local_song", { trackId });
export const deleteLocalData = () => invoke<void>("delete_local_data");
