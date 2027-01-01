export const NAVIGABLE_SOURCE_TYPES = new Set([
  "album",
  "playlist",
  "playlist-recs",
  "mix",
  "artist",
  "artist-tracks",
  "favorites",
  "radio",
  "save-for-later",
  "local",
  "local-album",
]);

export const isNavigableSource = (type?: string): boolean =>
  !!type && NAVIGABLE_SOURCE_TYPES.has(type);
