import type { LocalAlbum, LocalFolder, LocalLibrary, Track } from "../types";

export const LOCAL = 2 ** 52;
export const ALBUM_ID = LOCAL + 1000;

export const localSong = (n: number, over: Partial<Track> = {}): Track => ({
  id: LOCAL + n,
  title: `Song ${n}`,
  duration: 200,
  artist: { id: 0, name: "Ada Winter" },
  album: { id: ALBUM_ID, title: "Slow Ferry", cover: "local:ab" },
  trackNumber: n,
  audioQuality: "LOCAL",
  streamReady: true,
  local: { format: "FLAC 24/96", tagged: true },
  ...over,
});

export const localAlbum = (over: Partial<LocalAlbum> = {}): LocalAlbum => ({
  id: ALBUM_ID,
  title: "Slow Ferry",
  artist: "Ada Winter",
  cover: "local:ab",
  year: "2021",
  songCount: 2,
  duration: 400,
  ...over,
});

export const localFolder = (over: Partial<LocalFolder> = {}): LocalFolder => ({
  id: LOCAL + 5000,
  path: "/home/me/Music",
  songCount: 2,
  connected: true,
  ...over,
});

export const localLibrary = (
  over: Partial<LocalLibrary> = {},
): LocalLibrary => ({
  folders: [localFolder()],
  songs: [localSong(1), localSong(2)],
  albums: [localAlbum()],
  lastScan: 1_700_000_000,
  scanning: false,
  ...over,
});
