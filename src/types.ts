/** A local song's cover: only get_image_bytes can load it, not an <img>. */
export const isLocalCover = (cover: string): boolean =>
  cover.startsWith("local:");

// Helper to convert Tidal cover UUID to image URL
export function getTidalImageUrl(
  coverUuid: string | undefined,
  size: number = 320,
): string {
  if (!coverUuid) return "";

  // If it's already a full URL, return it as is (or resize if supported, but usually these are static)
  if (coverUuid.startsWith("http")) {
    return coverUuid;
  }

  // get_image_bytes reads these from disk, in two sizes
  if (isLocalCover(coverUuid)) {
    return `${coverUuid}/${size <= 320 ? 320 : 1280}`;
  }

  // Tidal cover UUIDs need to be converted: uuid with dashes -> path with slashes
  const path = coverUuid.replace(/-/g, "/");
  // Use standard Tidal sizes: 160, 320, 640, 1280
  // If an invalid size is requested, snap to the nearest supported size
  let validSize = 320;
  if (size <= 160) validSize = 160;
  else if (size <= 320) validSize = 320;
  else if (size <= 640) validSize = 640;
  else validSize = 1280;

  return `https://resources.tidal.com/images/${path}/${validSize}x${validSize}.jpg`;
}

// MULTIPLE_TOP_PROMOTIONS ("Featured") images are landscape promo banners served
// only at 550x400 (11:8) — the square sizes 403. Use this for those items.
export function getTidalPromoImageUrl(imageId: string | undefined): string {
  if (!imageId) return "";
  if (imageId.startsWith("http")) return imageId;
  const path = imageId.replace(/-/g, "/");
  return `https://resources.tidal.com/images/${path}/550x400.jpg`;
}

/**
 * Artist pictures use a different size set than album covers: 160 / 320 / 480 /
 * 750 squares, no 640 or 1280. Only 160 and 320 exist for every artist; 480 is
 * missing for many (lesser-known ones especially) and 750 for some, and a missing
 * size 403s. So anything up to 480 snaps to 320; only an explicit request above
 * 480 gets 750, for callers that step down on error.
 */
export function getTidalArtistImageUrl(
  uuid: string | undefined,
  size: number = 320,
): string {
  if (!uuid) return "";
  if (uuid.startsWith("http")) return uuid;
  const path = uuid.replace(/-/g, "/");
  let validSize = 750;
  if (size <= 160) validSize = 160;
  else if (size <= 480) validSize = 320;
  return `https://resources.tidal.com/images/${path}/${validSize}x${validSize}.jpg`;
}

// Helper to convert a Tidal videoCover UUID into an animated-cover mp4 URL.
// Mirrors getTidalImageUrl but targets /videos/ and .mp4. Numeric sizes snap to
// 640 / 1280; "origin" requests Tidal's native resolution.
export function getTidalVideoUrl(
  videoUuid: string | undefined,
  size: number | "origin" = 640,
): string {
  if (!videoUuid) return "";
  if (videoUuid.startsWith("http")) return videoUuid;
  const path = videoUuid.replace(/-/g, "/");
  if (size === "origin") {
    return `https://resources.tidal.com/videos/${path}/origin.mp4`;
  }
  const validSize = size <= 640 ? 640 : 1280;
  return `https://resources.tidal.com/videos/${path}/${validSize}x${validSize}.mp4`;
}

export interface MediaMetadata {
  tags: string[]; // "LOSSLESS" | "HIRES_LOSSLESS" | "DOLBY_ATMOS"
}

/** What only a song from the user's own files has. */
export interface LocalInfo {
  format: string;
  /** Has both a title and an artist tag. */
  tagged: boolean;
  /** The first of several artists; `artist.name` joins them all. */
  mainArtist?: string;
  albumArtist?: string;
  recordingMbid?: string;
}

export interface LocalAlbum {
  id: number;
  title: string;
  artist: string;
  cover?: string;
  year?: string;
  songCount: number;
  duration: number;
}

export interface LocalFolder {
  id: number;
  path: string;
  songCount: number;
  connected: boolean;
}

export interface LocalLibrary {
  folders: LocalFolder[];
  songs: Track[];
  albums: LocalAlbum[];
  /** Unix time in seconds. */
  lastScan: number | null;
  scanning: boolean;
}

export interface LocalScanProgress {
  read: number;
  found: number;
}

export interface Track {
  id: number;
  title: string;
  version?: string;
  artist?: {
    id: number;
    name: string;
    picture?: string;
    artistType?: string;
    handle?: string;
  };
  artists?: {
    id: number;
    name: string;
    picture?: string;
    artistType?: string;
    handle?: string;
  }[];
  album?: {
    id: number;
    title: string;
    cover?: string;
    vibrantColor?: string;
    videoCover?: string;
    releaseDate?: string;
  };
  duration: number;
  audioQuality?: string;
  trackNumber?: number;
  volumeNumber?: number;
  dateAdded?: string;
  isrc?: string;
  explicit?: boolean;
  ai?: boolean;
  popularity?: number;
  replayGain?: number;
  peak?: number;
  copyright?: string;
  url?: string;
  streamReady?: boolean;
  allowStreaming?: boolean;
  premiumStreamingOnly?: boolean;
  streamStartDate?: string;
  audioModes?: string[]; // "STEREO" | "DOLBY_ATMOS"
  mediaMetadata?: MediaMetadata;
  mixes?: { TRACK_MIX?: string; MASTER_TRACK_MIX?: string };
  /** From `/playlists/{id}/items`: "track" | "video". */
  itemType?: string;
  /** A playlist entry's own id; removal goes by it. */
  itemUuid?: string;
  /** Video thumbnail UUID (videos carry `imageId` instead of `album.cover`). */
  imageId?: string;
  local?: LocalInfo;
  _qid?: string;
}

export function getTrackDisplayTitle(track: {
  title: string;
  version?: string;
}): string {
  if (track.version) return `${track.title} (${track.version})`;
  return track.title;
}

/** What a radio was started from, so its heading can be shown in any language.
 *  The title and subtitle saved with it stay English. */
export interface RadioOf {
  kind: "track" | "artist";
  name: string;
  artistName?: string;
}

export interface ManualTrackSource {
  type: string;
  id: string | number;
  name: string;
  image?: string;
  subtitle?: string;
  mixType?: string;
  radioOf?: RadioOf;
}

export interface QueuedTrack extends Track {
  _qid: string;
  _source?: ManualTrackSource;
}

export interface AlbumDetail {
  id: number;
  title: string;
  version?: string;
  cover?: string;
  vibrantColor?: string;
  videoCover?: string;
  artist?: {
    id: number;
    name: string;
    picture?: string;
    artistType?: string;
    handle?: string;
  };
  artists?: {
    id: number;
    name: string;
    picture?: string;
    artistType?: string;
    handle?: string;
  }[];
  numberOfTracks?: number;
  numberOfVideos?: number;
  numberOfVolumes?: number;
  duration?: number;
  releaseDate?: string;
  upc?: string;
  /** "ALBUM" | "EP" | "SINGLE" */
  albumType?: string;
  copyright?: string;
  explicit?: boolean;
  ai?: boolean;
  popularity?: number;
  url?: string;
  audioQuality?: string;
  streamReady?: boolean;
  allowStreaming?: boolean;
  streamStartDate?: string;
  audioModes?: string[];
  mediaMetadata?: MediaMetadata;
}

export interface PaginatedTracks {
  items: Track[];
  totalNumberOfItems: number;
  offset: number;
  limit: number;
}

export interface Paginated<T> {
  items: T[];
  totalNumberOfItems: number;
  offset: number;
  limit: number;
}

export type SearchTab =
  | "all"
  | "tophits"
  | "tracks"
  | "videos"
  | "playlists"
  | "albums"
  | "artists";

type ViewTarget =
  | { type: "home" }
  | {
      type: "album";
      albumId: number;
      albumInfo?: { title: string; cover?: string; artistName?: string };
    }
  | {
      type: "playlist";
      playlistId: string;
      playlistInfo?: {
        title: string;
        image?: string;
        description?: string;
        creatorName?: string;
        numberOfTracks?: number;
        numberOfVideos?: number;
        isUserPlaylist?: boolean;
      };
    }
  | { type: "favorites" }
  | { type: "search"; query: string; tab?: SearchTab }
  | {
      type: "viewAll";
      title: string;
      apiPath: string;
      artistId?: number;
    }
  | {
      type: "artist";
      artistId: number;
      artistInfo?: { name: string; picture?: string };
    }
  | {
      type: "mix";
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
    }
  | { type: "explore" }
  | { type: "feed" }
  | { type: "saveForLater" }
  | { type: "local"; tab?: "songs" | "albums" }
  | { type: "localAlbum"; albumId: number }
  | { type: "explorePage"; apiPath: string; title: string }
  | {
      type: "artistTracks";
      artistId: number;
      artistName: string;
    }
  | {
      type: "libraryViewAll";
      libraryType: "playlists" | "albums" | "artists" | "mixes";
      folderId?: string;
      folderName?: string;
    }
  | { type: "profile" }
  | {
      type: "profilePlaylists";
      playlists: ProfilePlaylist[];
      profileName: string;
    };

export type AppView = ViewTarget & {
  __navId?: number;
  __navSession?: string;
};

export interface SearchResults {
  artists: {
    id: number;
    name: string;
    picture?: string;
    artworkId?: string;
    selectedAlbumCoverFallback?: string;
  }[];
  albums: AlbumDetail[];
  tracks: Track[];
  playlists: Playlist[];
  videos: TidalVideo[];
  topHitType?: string;
  topHits?: DirectHitItem[];
}

export interface DirectHitItem {
  hitType: string; // "ARTISTS", "ALBUMS", "TRACKS", "PLAYLISTS"
  id?: number;
  uuid?: string;
  name?: string;
  title?: string;
  picture?: string;
  artworkId?: string;
  selectedAlbumCoverFallback?: string;
  cover?: string;
  image?: string;
  artistName?: string;
  albumId?: number;
  albumTitle?: string;
  albumCover?: string;
  duration?: number;
  numberOfTracks?: number;
  /** ALBUMS hits only; TRACKS hits carry it on `track`. */
  ai?: boolean;
  /** Present on TRACKS hits: the complete track entity, carrying the artists[],
   *  explicit flag and album vibrantColor the flat fields above have no room for.
   *  Read it via buildTrackFromHit() rather than re-projecting the flat fields. */
  track?: Track;
  /** Present on VIDEOS hits: the complete video entity, for the same reason.
   *  Read it via buildVideoTrackFromHit(). */
  video?: TidalVideo;
}

export interface SuggestionTextItem {
  query: string;
  source: string; // "history" or "suggestion"
}

export interface SuggestionsResponse {
  textSuggestions: SuggestionTextItem[];
  directHits: DirectHitItem[];
}

export interface Playlist {
  uuid: string;
  title: string;
  description?: string;
  image?: string;
  numberOfTracks?: number;
  numberOfVideos?: number;
  creator?: { id: number; name?: string };
  /** "USER" | "EDITORIAL" | "ARTIST" */
  playlistType?: string;
  /** "PUBLIC" | "UNLISTED" */
  accessType?: string;
  duration?: number;
  lastUpdated?: string;
  squareImage?: string;
  sharingLevel?: string;
  addedAt?: string;
}

export interface AllPlaylistsResponse {
  items: Playlist[];
  totalNumberOfItems: number;
  offset: number;
  limit: number;
}

export interface PkceAuthParams {
  authorizeUrl: string;
  codeVerifier: string;
  clientUniqueKey: string;
}

export interface DeviceAuthResponse {
  deviceCode: string;
  userCode: string;
  verificationUri: string;
  verificationUriComplete?: string;
  expiresIn: number;
  interval: number;
}

export interface AuthTokens {
  access_token: string;
  refresh_token: string;
  expires_in: number;
  token_type: string;
  user_id?: number;
}

export interface Lyrics {
  trackId?: number;
  lyricsProvider?: string;
  providerCommontrackId?: string;
  providerLyricsId?: string;
  lyrics?: string;
  subtitles?: string;
  isRightToLeft: boolean;
}

export interface Credit {
  creditType: string;
  contributors: { name: string; id?: number }[];
}

export interface StreamInfo {
  url: string;
  codec?: string;
  bitDepth?: number;
  sampleRate?: number;
  audioQuality?: string;
  /** "STEREO" | "DOLBY_ATMOS" */
  audioMode?: string;
  /** "FULL" | "PREVIEW" */
  assetPresentation?: string;
  /** e.g. "FULL_REQUIRES_SUBSCRIPTION" */
  previewReason?: string;
  /** "application/dash+xml" | "application/vnd.tidal.bts" */
  manifestMimeType?: string;
  manifestHash?: string;
  trackId?: number;
  albumReplayGain?: number;
  albumPeakAmplitude?: number;
  trackReplayGain?: number;
  trackPeakAmplitude?: number;
  channels?: number;
  /** "int" | "float" */
  sampleType?: string;
}

export interface VideoStreamInfo {
  url: string;
  videoQuality: string;
  manifestMimeType: string;
  videoId: number;
}

export interface TidalVideo {
  id: number;
  title: string;
  duration: number;
  imageId?: string;
  vibrantColor?: string;
  quality?: string;
  type?: string;
  explicit?: boolean;
  adsPrePaywallOnly?: boolean;
  artist?: { id: number; name: string; picture?: string };
  artists?: { id: number; name: string; picture?: string }[];
}

// ==================== v2 Home Feed MIX types ====================

/** @public */
export interface MixTextInfo {
  color?: string | null;
  text: string;
}

/** @public */
export interface MixImage {
  size?: string;
  width?: number;
  height?: number;
  url: string;
}

/** @public */
export interface MixImageRef {
  imageUuid?: string;
  vibrantColor?: string;
}

/** @public */
export interface MixArtistRef {
  artistId?: number;
  artistName?: string;
  artistImage?: MixImageRef;
}

/** @public */
export interface MixTrackRef {
  trackId?: number;
  trackTitle?: string;
  trackGroup?: string;
  trackImage?: MixImageRef;
}

/** v2 home feed MIX entity — completely unique shape from other Tidal entities. */
export interface HomeFeedMix {
  id: string;
  /** "TRACK_MIX" | "ARTIST_MIX" | "HISTORY_ALLTIME_MIX" | "HISTORY_MONTHLY_MIX" | "HISTORY_YEARLY_MIX" */
  type?: string;
  titleTextInfo?: MixTextInfo;
  subtitleTextInfo?: MixTextInfo;
  shortSubtitleTextInfo?: MixTextInfo;
  description?: MixTextInfo;
  mixImages?: MixImage[];
  detailMixImages?: MixImage[];
  artist?: MixArtistRef;
  track?: MixTrackRef;
  contentBehavior?: string;
  countryCode?: string;
  isStableId?: boolean;
  sortType?: string;
  updated?: number;
  artifactIdType?: string;
}

/** Union of all item types that can appear in a v2 home feed section. */
/** @public */
export type HomeFeedItem =
  | (Track & { _itemType?: "TRACK" })
  | (AlbumDetail & { _itemType?: "ALBUM" })
  | (Playlist & { _itemType?: "PLAYLIST" })
  | (ArtistDetail & { _itemType?: "ARTIST" })
  | (HomeFeedMix & { _itemType?: "MIX" });

/** Promo/magazine card (uploads feed). Wraps an artifact (e.g. a playlist). */
export interface HomeMagazineItem {
  type: "MAGAZINE";
  data: {
    id: number;
    imageURL: string;
    artifactId: string;
    type: string; // e.g. "PLAYLIST"
    shortHeader?: string;
    shortSubHeader?: string;
    header?: string;
  };
  _itemType?: "MAGAZINE";
}

/** Deep-link shortcut (static feed shortcuts grid). */
export interface HomeDeepLinkItem {
  type: "DEEP_LINK";
  data: {
    title: string;
    id: string; // e.g. "tidal://my-collection/tracks"
    url: string;
    externalUrl: boolean;
  };
  _itemType?: "DEEP_LINK";
}

// `HomeItem` includes the new typed variants plus a permissive fallback for the
// many existing untyped item shapes (albums, playlists, tracks, mixes, artists).
export type HomeItem =
  | HomeMagazineItem
  | HomeDeepLinkItem
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  | (Record<string, any> & { type?: string; _itemType?: string });

// ==================== Home Page Types ====================

export type HomeFeedType = "STATIC" | "EDITORIAL" | "UPLOADS" | string;

export interface HomeTab {
  name: string;
  tabType: HomeFeedType;
}

export interface HomeSection {
  title: string;
  /** Same in every language; missing on v1 rows and older saved pages. */
  moduleId?: string;
  sectionType: string;
  items: HomeItem[];
  hasMore: boolean;
  apiPath?: string;
  /** The item a HORIZONTAL_LIST_WITH_CONTEXT row is based on ("Because you listened to"). */
  header?: HomeItem;
}

export interface HomePageResponse {
  title?: string;
  tabs: HomeTab[];
  sections: HomeSection[];
  cursor?: string;
}

export interface HomePageCached {
  home: HomePageResponse;
  isStale: boolean;
}

export interface ArtistRole {
  category: string;
  categoryId: number;
}

export interface ArtistDetail {
  id: number;
  name: string;
  picture?: string;
  artworkId?: string;
  selectedAlbumCoverFallback?: string;
  handle?: string;
  userId?: number;
  popularity?: number;
  url?: string;
  spotlighted?: boolean;
  artistTypes?: string[];
  artistRoles?: ArtistRole[];
  mixes?: Record<string, string>;
}

/** Parsed from the raw v1 pages/artist response on the frontend */
export interface ArtistPageData {
  artistName: string;
  picture?: string;
  bio?: string;
  bioSource?: string;
  followers?: number;
  radioMixId?: string;
  /** Dedicated artist artwork UUID (newer field; preferred over `picture`). */
  artworkId?: string;
  /** Album cover UUID TIDAL falls back to when the artist has no artwork. */
  albumCoverFallback?: string;
  topTracks: Track[];
  sections: ArtistPageSection[];
}

export interface ArtistPageSection {
  title: string;
  /** Untitled list of the artist's popular tracks; named where it's shown. */
  isPopularTracks?: boolean;
  type: string;
  items: (Track | AlbumDetail | ArtistDetail | Playlist | HomeFeedMix)[];
  apiPath?: string;
}

/** Union type describing a right-clickable media item (album / playlist / mix / artist) */
export type MediaItemType =
  | {
      type: "album";
      id: number;
      title: string;
      cover?: string;
      artistName?: string;
    }
  | {
      type: "playlist";
      uuid: string;
      title: string;
      image?: string;
      creatorName?: string;
    }
  | {
      type: "mix";
      mixId: string;
      title: string;
      image?: string;
      subtitle?: string;
      radioOf?: RadioOf;
    }
  | { type: "artist"; id: number; name: string; picture?: string }
  | {
      type: "video";
      id: number;
      title: string;
      imageId?: string;
      artist?: string;
      duration?: number;
      explicit?: boolean;
    };

export interface FavoriteMix {
  id: string;
  title: string;
  subTitle: string;
  mixType?: string;
  images?: {
    SMALL?: { url: string };
    MEDIUM?: { url: string };
    LARGE?: { url: string };
  };
}

export interface PlaybackSource {
  type: string;
  id: string | number;
  name: string;
  image?: string;
  subtitle?: string;
  mixType?: string;
  radioOf?: RadioOf;
  tracks: QueuedTrack[];
}

export interface PlaybackSnapshot {
  currentTrack: Track | null;
  queue: Track[];
  history: Track[];
  originalQueue?: Track[] | null;
  manualQueue?: Track[];
  playbackSource?: {
    type: string;
    id: string | number;
    name: string;
    image?: string;
    subtitle?: string;
    mixType?: string;
    radioOf?: RadioOf;
    tracks: Track[];
  } | null;
  contextSource?: {
    type: string;
    id: string | number;
    name: string;
    image?: string;
    subtitle?: string;
    mixType?: string;
    radioOf?: RadioOf;
    tracks: Track[];
  } | null;
}

/** @public */
export interface AllFavoriteIds {
  tracks: number[];
  albums: number[];
  artists: number[];
  playlists: string[];
}

// ==================== Album Page Types ====================

export interface AlbumPageCredit {
  creditType: string;
  contributors: { id?: number; name: string }[];
}

export interface AlbumPageReview {
  source?: string;
  text?: string;
}

export interface AlbumPageSection {
  title: string;
  sectionType: string;
  items: any[];
  apiPath?: string;
}

export interface AlbumPageResponse {
  album: AlbumDetail;
  tracks: Track[];
  totalTracks: number;
  vibrantColor?: string;
  copyright?: string;
  credits: AlbumPageCredit[];
  review?: AlbumPageReview;
  sections: AlbumPageSection[];
}

export interface AlbumPageCached {
  page: AlbumPageResponse;
  isStale: boolean;
}

// ==================== Feed ====================

/** @public */
export type FeedItemKind = "mix" | "album" | "unknown";

export interface FeedItem {
  kind: FeedItemKind;
  activityType: string;
  /** ISO-8601 with milliseconds and a Z suffix, e.g. "2026-08-01T00:00:00.000Z". */
  occurredAt: string;
  seen: boolean;
  /** Raw payload — feed rows render it through the existing item helpers. */
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  item: any;
}

export interface FeedResponse {
  items: FeedItem[];
  unseenCount: number;
}

// ==================== Playlist Folders (v2/my-collection/playlists/folders) ====================

export interface PlaylistFoldersResponse {
  lastModifiedAt: string;
  items: PlaylistFolderItem[];
  totalNumberOfItems: number;
  cursor: string | null;
}

export type CollectionItemType = "PLAYLIST" | "FOLDER";

export interface PlaylistFolderItem {
  trn: string;
  itemType: CollectionItemType;
  addedAt: string;
  lastModifiedAt: string;
  name: string;
  parent: string | null;
  data: PlaylistFolderData;
}

export interface PlaylistFolderCreator {
  id: number;
  name: string | null;
  picture: string | null;
  type: "TIDAL" | "USER";
}

export interface PlaylistFolderPromotedArtist {
  id: number;
  name: string;
  type: string;
}

export interface PlaylistFolderData {
  uuid: string;
  type: "EDITORIAL" | "USER";
  creator: PlaylistFolderCreator;
  curators: unknown[];
  contentBehavior: string;
  sharingLevel: string;
  status: string;
  source: string;
  title: string;
  description: string;
  image: string;
  squareImage: string;
  customImageUrl: string | null;
  url: string;
  created: string;
  lastUpdated: string;
  lastItemAddedAt: string;
  duration: number;
  numberOfTracks: number;
  numberOfVideos: number;
  promotedArtists: PlaylistFolderPromotedArtist[];
  trn: string;
  itemType: CollectionItemType;
}

export interface Folder {
  id: string;
  name: string;
  parent: string | null;
  addedAt: string;
  lastModifiedAt: string;
  /** Count of items in the folder, from API */
  totalNumberOfItems?: number;
}

export type PlaylistOrFolder =
  | { kind: "playlist"; data: Playlist }
  | { kind: "folder"; data: Folder };

// ==================== Profile (read-only) ====================

export interface ProfileArtFile {
  href: string;
  width?: number;
  height?: number;
}

export interface ProfilePlaylist {
  id: string;
  title: string;
  accessType?: string;
  numberOfTracks?: number;
  coverUrl?: string;
}

export interface ExternalLink {
  href: string;
  linkType: string;
}

export interface Profile {
  userId: number;
  artistId: number | null;
  name: string;
  handle: string | null;
  bio: string | null;
  bioId: string | null;
  pictureFiles: ProfileArtFile[];
  artworkId: string | null;
  blurHash: string | null;
  palette: string[];
  externalLinks: ExternalLink[];
  fanCount: number | null;
  publicPlaylists: ProfilePlaylist[];
}
