/**
 * AppInitializer — invisible component rendered once at the app root.
 *
 * Centralises all one-time and global side-effects so they execute exactly
 * once, regardless of how many components import the domain hooks.
 *
 * Uses usePlaybackActions() (zero-subscription) for all action callbacks,
 * and store.get() for one-time reads (no reactive subscriptions).
 */

import { useEffect, useRef, startTransition } from "react";
import { useSetAtom, useStore, useAtomValue } from "jotai";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { getCurrent, onOpenUrl } from "@tauri-apps/plugin-deep-link";
import { parseTidalUrl } from "../lib/tidalUrl";
import { isLocalTrack } from "../lib/localTracks";
import { localLibraryAtom } from "../atoms/local";
import { updateToastSeenAtom } from "../atoms/updates";
import { shouldShowUpdateToast, type UpdateInfo } from "../lib/updateToast";
import { recordUpdateCheck, showUpdateToast } from "../lib/appimageUpdate";
import {
  isUserError,
  safeErrorMessage,
  userErrorCode,
} from "../lib/errorUtils";
import { refreshApp } from "../lib/refreshApp";
import i18n from "../i18n";

// Atoms — write-only setters (no re-render from reading)
import {
  isAuthenticatedAtom,
  isAuthCheckingAtom,
  authTokensAtom,
  userNameAtom,
  currentUserAvatarAtom,
} from "../atoms/auth";
import { userPlaylistsAtom, deletedPlaylistIdsAtom } from "../atoms/playlists";
import {
  favoriteTrackIdsAtom,
  favoriteVideoIdsAtom,
  favoriteAlbumIdsAtom,
  favoritePlaylistUuidsAtom,
  followedArtistIdsAtom,
  favoriteMixIdsAtom,
} from "../atoms/favorites";
import { saveForLaterLoadedAtom } from "../atoms/saveForLater";
import { saveForLaterKey } from "../lib/saveForLater";
import { loadedSet } from "../lib/loadedSet";
import { currentViewAtom } from "../atoms/navigation";
import { currentVideoAtom, videoPlayingAtom } from "../atoms/video";
import {
  isPlayingAtom,
  currentTrackAtom,
  queueAtom,
  historyAtom,
  volumeAtom,
  toggleMute,
  exclusiveModeAtom,
  bitPerfectAtom,
  gaplessAtom,
  maxQualityAtom,
  exclusiveDeviceAtom,
  volumeNormalizationAtom,
  originalQueueAtom,
  manualQueueAtom,
  playbackSourceAtom,
  contextSourceAtom,
  shuffleAtom,
  repeatAtom,
  streamInfoAtom,
  signalPathAtom,
  useTrackGainAtom,
  userPausedAtom,
  type SignalPath,
} from "../atoms/playback";
import {
  decorationsAtom,
  drawerOpenAtom,
  feedUnseenCountAtom,
  maximizedPlayerAtom,
} from "../atoms/ui";
import { themeAtom } from "../atoms/theme";
import { tvModeAtom, tvVolumeOnTvAtom } from "../atoms/tv";
import { TV_VOLUME_STEP } from "./tv/tvKeys";
import {
  eqChangedDespiteProblemAtom,
  eqSaveFailedAtom,
  eqWindowAtom,
  receiveEqStateAtom,
} from "../atoms/equalizer";
import { useEqFileProblem } from "../hooks/useEqFileProblem";
import { proxySettingsAtom, type ProxySettings } from "../atoms/proxy";
import { privateSessionAtom } from "../atoms/session";
import {
  syncThemeToFile,
  applyExternalThemeFile,
  recreateThemeFile,
} from "../lib/themeFile";
import type { ThemeFile } from "../lib/theme";
import { eqGetState, type EqState } from "../api/equalizer";

// Stable action callbacks (no atom subscriptions)
import {
  cancelPendingResume,
  isPlayStarting,
  MAX_CONSECUTIVE_PLAY_FAILS,
  usePlaybackActions,
} from "../hooks/usePlaybackActions";
import {
  useGaplessPrefetch,
  type PendingNext,
} from "../hooks/useGaplessPrefetch";
import { useFavorites } from "../hooks/useFavorites";
import { useShortcuts } from "../hooks/useShortcuts";
import { useEqShortcut } from "../hooks/useEqShortcut";
import { useMcpBridge } from "../hooks/useMcpBridge";
import { useOverlayBridge } from "../hooks/useOverlayBridge";
import { useMprisFullscreen } from "../hooks/useMprisFullscreen";
import { useFullscreenEscape } from "../hooks/useFullscreenEscape";
import { useIdleInhibit } from "../hooks/useIdleInhibit";
import { useLocalLibrary } from "../hooks/useLocalLibrary";
import { useToast } from "../contexts/ToastContext";
import { nextPreviewNotice, showPreviewToast } from "../lib/previewNotice";
import {
  checkNetworkError,
  markNetworkErrorShown,
  savePlaybackQueue,
  loadPlaybackQueue,
  getHomePage,
  getAllFavoriteIds,
  getSaveForLaterIds,
  getFavoriteTracks,
  getFavoriteArtists,
  getFavoriteAlbums,
  getPlaylistFolders,
  normalizePlaylistFolders,
  getTrack,
  getProfile,
  getFeed,
  invalidateCache,
} from "../api/tidal";
import { pickProfileAvatarHref } from "./ProfilePage";

import type {
  AuthTokens,
  ManualTrackSource,
  Track,
  QueuedTrack,
  PlaybackSnapshot,
  PlaylistOrFolder,
  StreamInfo,
} from "../types";
import { getTidalImageUrl, getTrackDisplayTitle } from "../types";
import { sourcesAfterAdvance } from "../lib/gaplessPredict";
import {
  getTrackArtistDisplay,
  getTrackArtistDiscordDisplay,
  formatStreamQuality,
} from "../utils/itemHelpers";
import { formatExactKhz } from "../lib/localeFormat";
import { ensureQid, advanceCounterPast, stampQids } from "../lib/qid";
import {
  buildPlaybackSnapshot,
  followLocalLibrary,
  MAX_HISTORY_TRACKS,
  PLAYBACK_STATE_KEY,
  rehydrateSnapshot,
  type RuntimeTrackFields,
} from "../lib/localPlayback";
import {
  filterSnapshotTracks,
  isContentBlocked,
  readContentPrefs,
} from "../lib/contentFilter";
import {
  clearOffset,
  pushView,
  replaceView,
  scrollKey,
} from "../lib/scrollMemory";
import {
  initPositionInterpolator,
  destroyPositionInterpolator,
  notifySeek,
  getInterpolatedPosition,
  setResumePoint,
  clearResumePoint,
  noteAudioError,
  isPlaybackLoading,
  waitWhile,
} from "../lib/playbackPosition";
import { stopTrack } from "../lib/stopTrack";

/** Mirrors error_text in src-tauri/src/audio.rs: about the file itself, never the output. */
const FILE_UNREADABLE = "audio.fileUnreadable";

function isValidTrack(t: unknown): t is Track {
  return !!t && typeof (t as Track).id === "number";
}

function stripRuntimeTrackFields(track: Track): Track {
  const runtimeTrack = track as Track & RuntimeTrackFields;
  delete runtimeTrack._playingFrom;
  delete runtimeTrack._contextFrom;
  return track;
}

export function AppInitializer() {
  // Preload subscribes to auth state (single re-render on login)
  const isAuthenticated = useAtomValue(isAuthenticatedAtom);

  // ---- Auth atom setters (useSetAtom = write-only, no subscribe) ----
  const setIsAuthenticated = useSetAtom(isAuthenticatedAtom);
  const setIsAuthChecking = useSetAtom(isAuthCheckingAtom);
  const setAuthTokens = useSetAtom(authTokensAtom);
  const setUserName = useSetAtom(userNameAtom);
  const setCurrentUserAvatar = useSetAtom(currentUserAvatarAtom);
  const setUserPlaylists = useSetAtom(userPlaylistsAtom);
  const setSaveForLaterLoaded = useSetAtom(saveForLaterLoadedAtom);

  // ---- Playback atom setters (for restore from localStorage) ----
  const setCurrentTrack = useSetAtom(currentTrackAtom);
  const setQueue = useSetAtom(queueAtom);
  const setHistory = useSetAtom(historyAtom);
  const setOriginalQueue = useSetAtom(originalQueueAtom);
  const setManualQueue = useSetAtom(manualQueueAtom);
  const setPlaybackSource = useSetAtom(playbackSourceAtom);
  const setContextSource = useSetAtom(contextSourceAtom);

  // ---- Stable playback actions (no subscriptions) ----
  const {
    playSingle,
    playNext,
    playPrevious,
    pauseTrack,
    resumeTrack,
    togglePlayPause,
    setVolume,
    setBitPerfect,
    toggleShuffle,
    seekTo,
    predictNextTrack,
    advanceToTrack,
    playNextLockRef,
    autoplayIdsRef,
  } = usePlaybackActions();
  const pendingNextRef = useRef<PendingNext | null>(null);
  useGaplessPrefetch(predictNextTrack, pendingNextRef);
  const { addFavoriteTrack, removeFavoriteTrack, favoriteTrackIds } =
    useFavorites();
  useMcpBridge();
  useOverlayBridge();
  useLocalLibrary();
  const setDrawerOpen = useSetAtom(drawerOpenAtom);
  const setMaximized = useSetAtom(maximizedPlayerAtom);
  const setDecorations = useSetAtom(decorationsAtom);
  const setFeedUnseenCount = useSetAtom(feedUnseenCountAtom);
  const { showToast } = useToast();

  // ---- Store for one-time reads (volume, queue, history, etc.) — no subscription ----
  const store = useStore();

  // ---- Navigation ----
  const setCurrentView = useSetAtom(currentViewAtom);
  const deletedPlaylistIds = useAtomValue(deletedPlaylistIdsAtom);
  const deletedPlaylistIdsRef = useRef(deletedPlaylistIds);
  deletedPlaylistIdsRef.current = deletedPlaylistIds;

  // ---- Refs ----
  const volumeSyncedRef = useRef(false);
  // Apart from consecutiveFailCountAtom, which every successful start zeroes.
  const damagedInARowRef = useRef(0);

  // ================================================================
  //  WINDOW DECORATIONS — hydrate atom from backend on mount
  //  (independent of auth — needed for the titlebar to render correctly)
  // ================================================================
  useEffect(() => {
    invoke<boolean>("get_decorations")
      .then(setDecorations)
      .catch(() => {});
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // ================================================================
  //  UPDATE CHECK — toast when a newer GitHub release exists
  // ================================================================
  // Check GitHub for a newer release on launch; toast up to 3x per version.
  useEffect(() => {
    invoke<boolean>("get_update_check_on_launch")
      .catch(() => true)
      .then((enabled) => {
        if (enabled === false) return;
        return invoke<UpdateInfo>("check_for_update").then((info) => {
          recordUpdateCheck(store, info);
          const { show, next } = shouldShowUpdateToast(
            info,
            store.get(updateToastSeenAtom),
          );
          if (show) showUpdateToast(info, store, showToast);
          if (info.available) store.set(updateToastSeenAtom, next);
        });
      })
      .catch(() => {});
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // ================================================================
  //  PREVIEW NOTICE — the stream is a 30s preview (subscription inactive)
  // ================================================================
  useEffect(() => {
    let armed = true;
    return store.sub(streamInfoAtom, () => {
      const step = nextPreviewNotice(store.get(streamInfoAtom), armed);
      armed = step.armed;
      if (step.show) showPreviewToast(showToast);
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // ================================================================
  //  AUTH LOADING (one-time)
  // ================================================================
  useEffect(() => {
    const loadAuth = async () => {
      try {
        const tokens = await invoke<AuthTokens | null>("load_saved_auth");
        if (!tokens) {
          setIsAuthChecking(false);
          return;
        }

        let userId = tokens.user_id;
        if (!userId) {
          try {
            userId = await invoke<number>("get_session_user_id");
          } catch {
            // no user id available
          }
        }

        let activeTokens: AuthTokens = { ...tokens, user_id: userId };
        setAuthTokens(activeTokens);
        setIsAuthenticated(true);
        setIsAuthChecking(false); // show home immediately, playlists load in background

        // Nudge legacy device-code users to re-sign-in via PKCE (max 5 shows).
        invoke<boolean>("consume_legacy_auth_notice")
          .then((shouldShow) => {
            if (shouldShow) {
              showToast(i18n.t("browse:toast.oldSignIn"), "info", 10000);
            }
          })
          .catch(() => {});

        if (!userId) return;

        // User name is fetched in the [isAuthenticated]-keyed preload effect
        // below so it re-populates on in-session re-login, not just startup.

        // Exclusive mode settings (non-blocking, backend-authoritative)
        invoke<boolean>("get_exclusive_mode")
          .then((v) => store.set(exclusiveModeAtom, v))
          .catch(() => {});
        invoke<boolean>("get_bit_perfect")
          .then((v) => store.set(bitPerfectAtom, v))
          .catch(() => {});
        invoke<boolean>("get_gapless")
          .then((v) => store.set(gaplessAtom, v))
          .catch(() => {});
        invoke<string>("get_max_quality")
          .then((v) => store.set(maxQualityAtom, v))
          .catch(() => {});
        invoke<string | null>("get_exclusive_device")
          .then((v) => store.set(exclusiveDeviceAtom, v))
          .catch(() => {});
        invoke<boolean>("get_volume_normalization")
          .then((v) => store.set(volumeNormalizationAtom, v))
          .catch(() => {});
        invoke<ProxySettings>("get_proxy_settings")
          .then((v) => store.set(proxySettingsAtom, v))
          .catch(() => {});
        invoke<boolean>("get_private_session")
          .then((v) => store.set(privateSessionAtom, v))
          .catch(() => {});

        // Playlists (via folders endpoint)
        try {
          const result = await getPlaylistFolders("root", 0, 50);
          const normalized = normalizePlaylistFolders(result);
          const playlists = normalized.items
            .filter(
              (i): i is Extract<PlaylistOrFolder, { kind: "playlist" }> =>
                i.kind === "playlist",
            )
            .map((i) => i.data);
          setUserPlaylists(playlists);
        } catch (playlistErr: any) {
          console.error("Failed to load playlists:", playlistErr);
          checkNetworkError(playlistErr);

          const isAuthError = (err: unknown): boolean => {
            if (typeof err === "object" && err !== null) {
              const e = err as Record<string, unknown>;
              if (e.status === 401 || e.status === "401") return true;
              if (typeof e.body === "string" && e.body.includes("401"))
                return true;
            }
            return false;
          };

          if (isAuthError(playlistErr) && activeTokens) {
            try {
              const refreshed = await invoke<AuthTokens>("refresh_tidal_auth");
              activeTokens = refreshed;
              setAuthTokens(activeTokens);

              const retryResult = await getPlaylistFolders("root", 0, 50);
              const retryNormalized = normalizePlaylistFolders(retryResult);
              const retryPlaylists = retryNormalized.items
                .filter(
                  (i): i is Extract<PlaylistOrFolder, { kind: "playlist" }> =>
                    i.kind === "playlist",
                )
                .map((i) => i.data);
              setUserPlaylists(retryPlaylists);
            } catch (refreshErr) {
              console.error("Token refresh failed:", refreshErr);
              setIsAuthenticated(false);
              setAuthTokens(null);
              setUserPlaylists([]);
            }
          } else {
            setUserPlaylists([]);
          }
        }

        // Preload home page (fire-and-forget)
        getHomePage().catch(() => {});
      } catch (err) {
        console.error("Failed to load saved auth:", err);
        setIsAuthChecking(false);
      }
    };

    loadAuth();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // ================================================================
  //  NETWORK ERROR TOAST
  // ================================================================
  useEffect(() => {
    const handler = () => {
      // Every TV screen says so in place, with its own Try again.
      if (store.get(tvModeAtom)) return;
      const proxyEnabled = store.get(proxySettingsAtom).enabled;
      showToast(
        proxyEnabled
          ? i18n.t("browse:toast.networkErrorProxy")
          : i18n.t("browse:toast.networkError"),
        "error",
      );
    };
    window.addEventListener("network-error", handler);
    return () => window.removeEventListener("network-error", handler);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // ================================================================
  //  PRELOAD frequently accessed data after auth
  // ================================================================
  useEffect(() => {
    if (!isAuthenticated) return;

    const userId = store.get(authTokensAtom)?.user_id;
    if (!userId) return;

    // User name (non-blocking). Keyed on [isAuthenticated] so it re-populates
    // on in-session re-login, not just on the startup auto-restore.
    invoke<[string, string | null]>("get_user_profile", { userId })
      .then(([name]) => {
        if (name) setUserName(name);
      })
      .catch(() => {});

    // Topbar avatar (non-blocking). The lighter get_user_profile above returns
    // no picture, so getProfile is the source. pictureFiles is sorted desc by
    // width — smallest (last) is plenty for a tiny round avatar.
    getProfile(userId)
      .then((p) => setCurrentUserAvatar(pickProfileAvatarHref(p.pictureFiles)))
      .catch(() => {});

    // Favorite IDs — unified endpoint (tracks/albums/artists/playlists in one call)
    // Runs immediately on auth (both saved-token restore AND fresh login).
    const tracks = loadedSet(store, favoriteTrackIdsAtom);
    const albums = loadedSet(store, favoriteAlbumIdsAtom);
    const artists = loadedSet(store, followedArtistIdsAtom);
    const playlists = loadedSet(store, favoritePlaylistUuidsAtom);
    const mixes = loadedSet(store, favoriteMixIdsAtom);
    const videos = loadedSet(store, favoriteVideoIdsAtom);
    let signedIn = true;

    getAllFavoriteIds(userId)
      .then((ids) => {
        tracks.arrive(ids.tracks);
        albums.arrive(ids.albums);
        artists.arrive(ids.artists);
        playlists.arrive(ids.playlists);
      })
      .catch((error) => console.error("Failed to load favorite IDs:", error));

    // Mix IDs still separate (v2 endpoint, not in unified response)
    invoke<string[]>("get_favorite_mix_ids")
      .then((ids) => mixes.arrive(ids))
      .catch((error) =>
        console.error("Failed to load favorite mix IDs:", error),
      );

    getSaveForLaterIds()
      .then((refs) => {
        if (signedIn) setSaveForLaterLoaded(refs.map(saveForLaterKey));
      })
      .catch((e) => console.error("Failed to load Save for Later IDs:", e));

    // Video IDs separate (not in unified favorite-ids response)
    invoke<number[]>("get_favorite_video_ids", { userId })
      .then((ids) => videos.arrive(ids))
      .catch((error) =>
        console.error("Failed to load favorite video IDs:", error),
      );

    // Activity feed — fetched at startup so the sidebar unread dot is correct
    // before the user ever opens the page. Also warms the backend feed cache.
    getFeed(userId)
      .then((feed) => setFeedUnseenCount(feed.unseenCount))
      .catch((error) => console.error("Failed to load feed:", error));

    // Non-blocking background preload (2s delay to avoid startup congestion)
    const timer = setTimeout(() => {
      // Preload in parallel (errors are non-fatal)
      Promise.all([
        getFavoriteTracks(userId, 0, 50).catch(() => {}),
        getFavoriteArtists(userId, 0, 20).catch(() => {}),
        getFavoriteAlbums(userId, 0, 20).catch(() => {}),
      ]).then(() => {
        console.log("[Preload] Cache warmed");
      });
    }, 2000);

    return () => {
      clearTimeout(timer);
      signedIn = false;
      for (const s of [tracks, albums, artists, playlists, mixes, videos])
        s.cancel();
    };
  }, [isAuthenticated]);

  // ================================================================
  //  DEEP LINK HANDLING (tidal:// URIs)
  // ================================================================
  const deepLinkQueueRef = useRef<string | null>(null);
  const handledUrlRef = useRef<string | null>(null);

  // Register listener on mount — queues URL if not yet authenticated
  useEffect(() => {
    let unlisten: (() => void) | undefined;

    onOpenUrl((urls) => {
      const url = urls[0];
      if (!url) return;
      if (!store.get(isAuthenticatedAtom)) {
        deepLinkQueueRef.current = url;
        return;
      }
      handleDeepLink(url);
    }).then((fn) => {
      unlisten = fn;
    });

    return () => unlisten?.();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // After auth, check cold-start URL and drain queue
  useEffect(() => {
    if (!isAuthenticated) return;

    // Cold start: app launched via deep link
    getCurrent()
      .then((urls) => {
        const url = urls?.[0];
        if (url) handleDeepLink(url);
      })
      .catch(() => {});

    // Queued from warm-start before auth
    if (deepLinkQueueRef.current) {
      handleDeepLink(deepLinkQueueRef.current);
      deepLinkQueueRef.current = null;
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [isAuthenticated]);

  function handleDeepLink(url: string) {
    // Deduplicate: getCurrent() and onOpenUrl can both fire for the same cold-start URL
    if (handledUrlRef.current === url) return;
    handledUrlRef.current = url;

    const action = parseTidalUrl(url);
    if (!action) return;

    if (action.kind === "navigate") {
      const stamped = pushView(action.view);
      startTransition(() => setCurrentView(stamped));
    } else {
      // playTrack: fetch track metadata, then play
      getTrack(action.trackId)
        .then((track) => playSingle(track))
        .catch((err) => console.error("Deep link play failed:", err));
    }
  }

  // ================================================================
  //  PLAYBACK RESTORE + PERSISTENCE (merged into one effect)
  //  1. Restore from backend disk → localStorage fallback
  //  2. After restore completes, subscribe to atom changes for persistence
  //  Merging avoids race: separate effects meant persistence subscriptions
  //  were never set up because the guard ref was still false.
  // ================================================================
  useEffect(() => {
    let cancelled = false;
    let unsub1: (() => void) | null = null;
    let unsub2: (() => void) | null = null;
    let unsub3: (() => void) | null = null;
    let unsub4: (() => void) | null = null;
    let unsub5: (() => void) | null = null;
    let unsub6: (() => void) | null = null;
    let unsub7: (() => void) | null = null;
    let backendTimer: ReturnType<typeof setTimeout> | null = null;
    let latestJson: string | null = null;

    const restoreSnapshot = (raw: string) => {
      const parsed = JSON.parse(raw) as Partial<PlaybackSnapshot>;
      const prefs = readContentPrefs(store);

      const parsedCurrent =
        parsed.currentTrack && typeof parsed.currentTrack.id === "number"
          ? stripRuntimeTrackFields(parsed.currentTrack as Track)
          : null;
      const restoredCurrentTrack =
        parsedCurrent && !isContentBlocked(parsedCurrent, prefs)
          ? parsedCurrent
          : null;

      const restoredQueue = filterSnapshotTracks(
        Array.isArray(parsed.queue)
          ? parsed.queue
              .filter((t): t is Track => !!t && typeof t.id === "number")
              .map(stripRuntimeTrackFields)
          : [],
        prefs,
      );

      const restoredHistory = filterSnapshotTracks(
        Array.isArray(parsed.history)
          ? parsed.history
              .filter((t): t is Track => !!t && typeof t.id === "number")
              .map(stripRuntimeTrackFields)
          : [],
        prefs,
      );
      const cappedHistory =
        restoredHistory.length > MAX_HISTORY_TRACKS
          ? restoredHistory.slice(restoredHistory.length - MAX_HISTORY_TRACKS)
          : restoredHistory;

      const restoredOriginalQueue = Array.isArray(parsed.originalQueue)
        ? filterSnapshotTracks(
            parsed.originalQueue
              .filter(isValidTrack)
              .map((t) =>
                ensureQid(stripRuntimeTrackFields(t as Track) as QueuedTrack),
              ),
            prefs,
          )
        : null;

      const restoredManualQueue = filterSnapshotTracks(
        Array.isArray(parsed.manualQueue)
          ? parsed.manualQueue
              .filter(isValidTrack)
              .map((t) =>
                ensureQid(stripRuntimeTrackFields(t as Track) as QueuedTrack),
              )
          : [],
        prefs,
      );

      const restoredPlaybackSource = parsed.playbackSource
        ? {
            ...parsed.playbackSource,
            tracks: filterSnapshotTracks(
              parsed.playbackSource.tracks
                .filter(isValidTrack)
                .map((t) =>
                  ensureQid(stripRuntimeTrackFields(t as Track) as QueuedTrack),
                ),
              prefs,
            ),
          }
        : null;

      const restoredContextSource = parsed.contextSource
        ? {
            ...parsed.contextSource,
            tracks: filterSnapshotTracks(
              parsed.contextSource.tracks
                .filter(isValidTrack)
                .map((t) =>
                  ensureQid(stripRuntimeTrackFields(t as Track) as QueuedTrack),
                ),
              prefs,
            ),
          }
        : null;

      // Something started while the queue was loading, by a link for one: it
      // keeps playing, as if it had been started after the restore.
      if (store.get(currentTrackAtom)) {
        if (store.get(historyAtom).length === 0)
          setHistory(stampQids(cappedHistory));
        if (store.get(manualQueueAtom).length === 0)
          setManualQueue(stampQids(restoredManualQueue));
        return;
      }

      if (restoredCurrentTrack) setCurrentTrack(restoredCurrentTrack);
      if (Array.isArray(parsed.queue)) setQueue(restoredQueue);
      if (Array.isArray(parsed.history)) setHistory(cappedHistory);
      if (Array.isArray(parsed.originalQueue)) {
        setOriginalQueue(restoredOriginalQueue);
      } else {
        setOriginalQueue(null);
      }
      if (Array.isArray(parsed.manualQueue))
        setManualQueue(restoredManualQueue);
      if (restoredPlaybackSource) setPlaybackSource(restoredPlaybackSource);
      if (restoredContextSource) setContextSource(restoredContextSource);

      // Advance QID counter past all restored _qid values to prevent collisions
      const allRestored = [
        ...restoredQueue,
        ...cappedHistory,
        ...restoredManualQueue,
        ...(restoredOriginalQueue || []),
        ...(restoredPlaybackSource?.tracks || []),
        ...(restoredContextSource?.tracks || []),
        ...(restoredCurrentTrack ? [restoredCurrentTrack] : []),
      ]
        .filter(isValidTrack)
        .map((t) => ensureQid(t as QueuedTrack));
      advanceCounterPast(allRestored);
    };

    const restore = async () => {
      try {
        const backendRaw = await loadPlaybackQueue();
        if (backendRaw) {
          restoreSnapshot(await rehydrateSnapshot(backendRaw));
          return;
        }
      } catch {
        // Backend unavailable — fall through to localStorage
      }

      try {
        const raw = localStorage.getItem(PLAYBACK_STATE_KEY);
        if (raw) restoreSnapshot(await rehydrateSnapshot(raw));
      } catch (err) {
        console.error("Failed to restore playback state:", err);
      }
    };

    const setupPersistence = () => {
      let dirty = false;
      let queued = false;

      const flush = () => {
        queued = false;
        if (!dirty) return;
        dirty = false;

        const json = buildPlaybackSnapshot(store);
        latestJson = json;

        // Immediate localStorage write
        try {
          localStorage.setItem(PLAYBACK_STATE_KEY, json);
        } catch (err) {
          console.error("Failed to persist playback state:", err);
        }

        // Debounced backend disk write (2s) to avoid excessive I/O
        if (backendTimer) clearTimeout(backendTimer);
        backendTimer = setTimeout(() => {
          backendTimer = null;
          latestJson = null;
          savePlaybackQueue(json).catch((err) =>
            console.error("Failed to save playback queue to backend:", err),
          );
        }, 2000);
      };

      const markDirty = () => {
        dirty = true;
        if (!queued) {
          queued = true;
          queueMicrotask(flush);
        }
      };

      unsub1 = store.sub(currentTrackAtom, markDirty);
      unsub2 = store.sub(queueAtom, markDirty);
      unsub3 = store.sub(historyAtom, markDirty);
      unsub4 = store.sub(manualQueueAtom, markDirty);
      unsub5 = store.sub(originalQueueAtom, markDirty);
      unsub6 = store.sub(playbackSourceAtom, markDirty);
      unsub7 = store.sub(contextSourceAtom, markDirty);
    };

    restore().finally(() => {
      if (cancelled) return;
      setupPersistence();
      // Read while the restore was still looking its songs up.
      const library = store.get(localLibraryAtom);
      if (library) void followLocalLibrary(store, library);
      // After a reload the backend may still be playing the restored track.
      invoke<boolean>("is_audio_playing")
        .then((playing) => {
          if (
            playing &&
            !cancelled &&
            store.get(currentTrackAtom) &&
            !store.get(isPlayingAtom)
          ) {
            store.set(isPlayingAtom, true);
          }
        })
        .catch(() => {});
    });

    return () => {
      cancelled = true;
      unsub1?.();
      unsub2?.();
      unsub3?.();
      unsub4?.();
      unsub5?.();
      unsub6?.();
      unsub7?.();
      if (backendTimer) clearTimeout(backendTimer);
      // Flush pending save on unmount
      if (latestJson) {
        savePlaybackQueue(latestJson).catch((err) =>
          console.error("Failed to flush playback queue on unmount:", err),
        );
      }
    };
  }, [store]);

  // ================================================================
  //  THEME FILE WRITE-THROUGH — persist themeAtom ->
  //  CONFIG_SONE_DIR/theme.json
  // ================================================================
  useEffect(() => {
    let timer: ReturnType<typeof setTimeout> | null = null;
    const unsub = store.sub(themeAtom, () => {
      if (timer) clearTimeout(timer);
      timer = setTimeout(() => {
        timer = null;
        void syncThemeToFile(store.get(themeAtom));
      }, 150);
    });
    return () => {
      unsub();
      if (timer) clearTimeout(timer);
    };
  }, [store]);

  // ================================================================
  //  EXTERNAL THEME FILE — applied when the backend watcher reports a
  //  change, so an edit lands even while unfocused or in the tray
  // ================================================================
  useEffect(() => {
    const apply = (file: ThemeFile) =>
      applyExternalThemeFile(
        file,
        () => store.get(themeAtom),
        (t) => store.set(themeAtom, t),
      );
    const unlisten = listen<ThemeFile | null>("theme-file-changed", (event) => {
      if (event.payload === null) {
        // Deleted while running -- put it back from the live theme.
        void recreateThemeFile(store.get(themeAtom));
        return;
      }
      apply(event.payload);
    });
    // An edit made between the pre-render read and this listener attaching
    // was reported to nobody, and the watcher won't report it again.
    void unlisten
      .then(() => invoke<ThemeFile | null>("theme_file_get"))
      .then((file) => {
        if (file) apply(file);
      })
      .catch(() => {});
    return () => {
      void unlisten.then((fn) => fn());
    };
  }, [store]);

  // An outdated mix is re-fetched in the background; drop the in-memory copy
  // so the next open gets the new one.
  useEffect(() => {
    const unlisten = listen<string>("mix-page-refreshed", (event) => {
      invalidateCache(`mix-page:${event.payload}`);
    });
    return () => {
      void unlisten.then((fn) => fn());
    };
  }, []);

  // ================================================================
  //  VOLUME SYNC to backend (one-time, reads volume from store)
  // ================================================================
  useEffect(() => {
    if (volumeSyncedRef.current) return;
    volumeSyncedRef.current = true;
    // Never push a persisted volume into a bit-perfect pipeline — it must stay at
    // unity. bitPerfectAtom hydrates asynchronously (get_bit_perfect resolves AFTER
    // this mount effect), so reading the atom here yields its default `false` and
    // leaks a non-unity volume (e.g. one set during video) on cold start. Read the
    // authoritative value from the backend instead.
    (async () => {
      let bitPerfect = store.get(bitPerfectAtom);
      try {
        bitPerfect = await invoke<boolean>("get_bit_perfect");
      } catch {
        // Fall back to the atom's current value on IPC failure.
      }
      if (!bitPerfect) {
        const vol = store.get(volumeAtom);
        invoke("set_volume", { level: vol }).catch(() => {});
      }
    })();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // ================================================================
  //  GAPLESS ADVANCE — adopt the next track the backend already switched to.
  //  AUDIO REALITY WINS: the backend commits the gapless audio switch
  //  unilaterally, so this listener is undroppable — it always reconciles
  //  the queue and adopts the now-playing track. NEVER gated on
  //  playNextLockRef (a gapless advance is not a skip).
  // ================================================================
  useEffect(() => {
    const unlisten = listen<{ trackId: number; qid: string }>(
      "track-advanced",
      (e) => {
        const { trackId, qid } = e.payload;
        damagedInARowRef.current = 0;
        const pending = pendingNextRef.current;
        pendingNextRef.current = null;

        // Reconcile: remove EXACTLY ONE instance — the one matching qid — from
        // whichever queue holds it. Do NOT broadly filter by id: a playlist/queue
        // can contain the same id twice (distinct _qid).
        const qidOf = (t: Track) =>
          (t as { _qid?: string })._qid ?? String(t.id);
        const removeAt = (arr: Track[], i: number) => [
          ...arr.slice(0, i),
          ...arr.slice(i + 1),
        ];
        // "Playing from" follows the track, as it does in playNext.
        const followSource = (
          fromManualQueue: boolean,
          trackSource?: ManualTrackSource,
        ) => {
          const next = sourcesAfterAdvance({
            fromManualQueue,
            trackSource,
            playbackSource: store.get(playbackSourceAtom),
            contextSource: store.get(contextSourceAtom),
          });
          store.set(playbackSourceAtom, next.playbackSource);
          store.set(contextSourceAtom, next.contextSource);
        };
        const mq = store.get(manualQueueAtom);
        const mi = mq.findIndex((t) => qidOf(t) === qid);
        if (mi >= 0) {
          // Manual-queue removal — like playNext's manual drain, do NOT touch originalQueueAtom.
          store.set(manualQueueAtom, removeAt(mq, mi));
          followSource(true, (mq[mi] as QueuedTrack)._source);
        } else {
          const q = store.get(queueAtom);
          let qi = q.findIndex((t) => qidOf(t) === qid);
          // Fallback: a reshuffle in the sub-debounce window can re-stamp qids, so the
          // armed qid may not match. Remove the first instance by trackId instead, so no
          // duplicate lingers.
          if (qi < 0) qi = q.findIndex((t) => t.id === trackId);
          if (qi >= 0) {
            store.set(queueAtom, removeAt(q, qi));
            followSource(false);
            // CRITICAL: mirror playNext's context drain — keep originalQueueAtom in sync, or
            // it accumulates phantom played tracks and corrupts playPrevious's source-fallback
            // splice and shuffle-off ordering.
            const orig = store.get(originalQueueAtom);
            if (orig)
              // Filter by _qid ONLY (mirrors playNext's drain) — a broad `t.id` filter
              // would wipe duplicate-id tracks (the Bug 7b regression). qid is per-instance.
              store.set(
                originalQueueAtom,
                orig.filter((t) => qidOf(t) !== qid),
              );
          }
          // Parity with playNext's context drain: an autoplay track can be gapless-armed.
          autoplayIdsRef?.current?.delete(trackId);
        }

        if (pending && pending.trackId === trackId) {
          advanceToTrack(pending.track, pending.streamInfo);
        } else {
          // Rare: stash missing/mismatched but audio IS already playing trackId (audio reality
          // wins). Use the PURE get_stream_info — NOT set_next_track (which would re-arm the
          // now-playing track as the next-to-play, causing a repeat loop). Then adopt it.
          Promise.all([
            invoke<StreamInfo>("get_stream_info", {
              trackId,
              useTrackGain: store.get(useTrackGainAtom),
            }),
            invoke<Track>("get_track", { trackId }),
          ])
            .then(([info, t]) => advanceToTrack(t, info))
            .catch((err) => {
              // give up; signal-path heartbeat + next user action recover
              console.warn(
                "[gapless] track-advanced stash-miss recovery failed",
                err,
              );
            });
        }
        // prefetch hook re-fires on the queue/currentTrack change → registers the new next
      },
    );
    return () => {
      unlisten.then((fn) => fn());
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [store, advanceToTrack]);

  // ================================================================
  //  AUTO-PLAY next track when current finishes
  //  Listens for the "track-finished" Tauri event the audio thread emits on
  //  the pipeline's end of stream (errors emit "audio-error" instead).
  // ================================================================
  useEffect(() => {
    // The song before it ended, and moving on would cancel the one starting.
    // But the end of a very short song can beat the reply to its own play.
    const moveOnIfEnded = async () => {
      await waitWhile(isPlayStarting);
      if (!store.get(isPlayingAtom)) return;
      const ended = await invoke<boolean>("is_track_finished").catch(
        () => false,
      );
      if (ended && !isPlayStarting()) await playNext();
    };
    const unlisten = listen("track-finished", () => {
      damagedInARowRef.current = 0;
      clearResumePoint();
      store.set(streamInfoAtom, null);
      if (isPlayStarting()) void moveOnIfEnded();
      else playNext();
    });
    return () => {
      unlisten.then((fn) => fn());
    };
  }, [playNext]);

  // ================================================================
  //  SIGNAL PATH (transparency panel)
  //  Initial snapshot + reactive updates whenever the audio thread
  //  records a change in mode / format / output / alterations.
  // ================================================================
  useEffect(() => {
    // Attach listener FIRST so any event during initial fetch isn't lost.
    const unlisten = listen<SignalPath>("signal-path-changed", (e) => {
      store.set(signalPathAtom, e.payload);
    });
    // Initial fetch uses the new refresh command (which probes ground truth)
    // and only writes if no event has already populated the atom.
    invoke<SignalPath>("refresh_signal_path")
      .then((sp) => {
        if (store.get(signalPathAtom) === null) {
          store.set(signalPathAtom, sp);
        }
      })
      .catch(() => {});
    return () => {
      unlisten.then((fn) => fn());
    };
  }, [store]);

  // ================================================================
  //  EQUALIZER
  // ================================================================
  useEffect(() => {
    const receive = (state: EqState) => store.set(receiveEqStateAtom, state);
    const unlisten = listen<EqState>("eq-changed", (e) => receive(e.payload));
    // Asked for once it listens, so that no change is missed in between.
    void unlisten
      .then(() => eqGetState(false))
      .then(receive)
      .catch(() => {});
    return () => {
      void unlisten.then((fn) => fn());
    };
  }, [store]);

  const hasEqSaveFailed = useAtomValue(eqSaveFailedAtom);
  useEffect(() => {
    if (hasEqSaveFailed)
      showToast(i18n.t("player:equalizer.notSaved"), "error", 5000);
  }, [hasEqSaveFailed, showToast]);

  const isEqOpen = useAtomValue(eqWindowAtom) !== "closed";
  const isEqChanged = useAtomValue(eqChangedDespiteProblemAtom);
  useEqFileProblem(isEqOpen || isEqChanged);

  // ================================================================
  //  AUDIO ERROR HANDLING
  //  Async GStreamer bus errors (device busy, pipeline failures, etc.)
  // ================================================================
  useEffect(() => {
    const skipDamaged = async (track: Track) => {
      const isCurrent = () => store.get(currentTrackAtom)?._qid === track._qid;
      // The error can beat the reply to the play that started this song.
      await waitWhile(
        () => isCurrent() && (playNextLockRef.current || isPlaybackLoading()),
      );
      if (!isCurrent()) return;
      if (store.get(userPausedAtom)) {
        store.set(isPlayingAtom, false);
        return;
      }
      if (++damagedInARowRef.current >= MAX_CONSECUTIVE_PLAY_FAILS) {
        damagedInARowRef.current = 0;
        store.set(isPlayingAtom, false);
        showToast(i18n.t("menus:playback.stoppedAfterFailures"), "error");
        return;
      }
      showToast(
        i18n.t("browse:toast.skippingDamaged", {
          title: getTrackDisplayTitle(track),
        }),
        "error",
      );
      await playNext({ explicit: true });
    };

    const unlisten = listen<{
      kind: string;
      message?: unknown;
      cause?: "network" | "ended_early" | "other";
      position?: number;
    }>("audio-error", (event) => {
      noteAudioError();
      store.set(isPlayingAtom, false);
      const { kind, cause, position } = event.payload;
      const message = safeErrorMessage(event.payload.message, "");
      if (kind === "device_disconnected" || kind === "playback_error") {
        store.set(streamInfoAtom, null);
      }
      const track = store.get(currentTrackAtom);
      const isLocal = isLocalTrack(track);
      const isDamaged =
        isLocal && kind === "playback_error" && cause === "ended_early";
      if (typeof position === "number" && track) {
        if (!isDamaged) setResumePoint(track.id, position);
        invoke("notify_track_paused").catch(() => {});
      }
      if (track && isDamaged) {
        clearResumePoint();
        void skipDamaged(track);
      } else if (
        isLocal &&
        kind === "playback_error" &&
        (cause === "network" ||
          (cause === "other" &&
            (!message ||
              userErrorCode(event.payload.message) === FILE_UNREADABLE)))
      ) {
        showToast(i18n.t("browse:toast.stoppedFile"), "error");
      } else if (kind === "device_busy") {
        showToast(i18n.t("browse:toast.deviceBusy"), "error");
      } else if (
        kind === "playback_error" &&
        (cause === "network" || cause === "ended_early")
      ) {
        // The requests that fail alongside the stream would follow this
        // with a generic network toast saying the same thing.
        markNetworkErrorShown();
        showToast(
          store.get(proxySettingsAtom).enabled
            ? i18n.t("browse:toast.stoppedProxy")
            : i18n.t("browse:toast.stoppedStream"),
          "error",
        );
      } else if (
        kind === "playback_error" &&
        cause === "other" &&
        (!message || message.startsWith("Internal data stream error"))
      ) {
        showToast(i18n.t("browse:toast.stoppedTrack"), "error");
      } else {
        const display =
          message.length > 80 && !isUserError(event.payload.message)
            ? message.slice(0, 80) + "…"
            : message || i18n.t("common:playbackError");
        showToast(display, "error");
      }
    });
    return () => {
      unlisten.then((fn) => fn());
    };
  }, [store, showToast, playNext, playNextLockRef]);

  // ================================================================
  //  RESAMPLING NOTIFICATION — toast when exclusive mode resamples
  // ================================================================
  useEffect(() => {
    const unlisten = listen<{ from: number; to: number }>(
      "audio-resampled",
      (event) => {
        const { from, to } = event.payload;
        const rate = (hz: number) =>
          hz >= 1000 ? `${formatExactKhz(hz)}kHz` : `${hz}Hz`;
        showToast(
          i18n.t("browse:toast.resampling", { from: rate(from), to: rate(to) }),
          "info",
        );
      },
    );
    return () => {
      unlisten.then((fn) => fn());
    };
  }, [showToast]);

  // ================================================================
  //  BIT-DEPTH CHANGE — toast when bit-perfect promotes sample format
  // ================================================================
  useEffect(() => {
    const unlisten = listen<{ from: string; to: string }>(
      "audio-bit-depth-changed",
      (event) => {
        const { from, to } = event.payload;
        // A local file can be float or surround, which does lose something.
        showToast(
          i18n.t(
            isLocalTrack(store.get(currentTrackAtom))
              ? "browse:toast.formatConverted"
              : "browse:toast.formatChanged",
            { from, to },
          ),
          "info",
        );
      },
    );
    return () => {
      unlisten.then((fn) => fn());
    };
  }, [showToast, store]);

  // ================================================================
  //  SCROBBLE AUTH ERROR — toast when a provider's session expires
  // ================================================================
  useEffect(() => {
    const unlisten = listen<string>("scrobble-auth-error", (event) => {
      const provider = event.payload;
      const name =
        provider === "lastfm"
          ? "Last.fm"
          : provider === "listenbrainz"
            ? "ListenBrainz"
            : provider === "librefm"
              ? "Libre.fm"
              : provider;
      showToast(
        i18n.t("browse:toast.scrobbleExpired", { service: name }),
        "error",
      );
    });
    return () => {
      unlisten.then((fn) => fn());
    };
  }, [showToast]);

  // ================================================================
  //  SYNC PLAYBACK ERROR HANDLING
  //  Catches invoke failures from playTrack/resumeTrack/playPrevious
  // ================================================================
  useEffect(() => {
    const handler = (e: Event) => {
      const detail = (e as CustomEvent<string>).detail;
      showToast(detail || i18n.t("common:playbackFailed"), "error");
    };
    window.addEventListener("playback-error", handler);
    return () => window.removeEventListener("playback-error", handler);
  }, [showToast]);

  // ================================================================
  //  TRAY & GLOBAL MEDIA KEY EVENTS
  //  Backend emits these from tray menu clicks and global shortcut handler.
  // ================================================================
  useEffect(() => {
    const unlistenToggle = listen("tray:toggle-play", () => {
      togglePlayPause();
    });
    const unlistenNext = listen("tray:next-track", () => {
      playNext({ explicit: true });
    });
    const unlistenPrev = listen("tray:prev-track", () => {
      playPrevious();
    });
    const unlistenMprisPlay = listen("mpris:play", () => {
      const playing = store.get(currentVideoAtom)
        ? store.get(videoPlayingAtom)
        : store.get(isPlayingAtom);
      if (!playing) resumeTrack();
    });
    const unlistenMprisPause = listen("mpris:pause", () => {
      const playing = store.get(currentVideoAtom)
        ? store.get(videoPlayingAtom)
        : store.get(isPlayingAtom);
      if (playing) pauseTrack();
    });
    const unlistenMprisStop = listen("mpris:stop", () => {
      cancelPendingResume();
      clearResumePoint();
      store.set(userPausedAtom, true);
      void stopTrack();
      store.set(isPlayingAtom, false);
    });
    return () => {
      unlistenToggle.then((fn) => fn());
      unlistenNext.then((fn) => fn());
      unlistenPrev.then((fn) => fn());
      unlistenMprisPlay.then((fn) => fn());
      unlistenMprisPause.then((fn) => fn());
      unlistenMprisStop.then((fn) => fn());
    };
  }, [store, playNext, playPrevious, pauseTrack, resumeTrack, togglePlayPause]);

  // ================================================================
  //  TRAY TOOLTIP — update with current track info
  // ================================================================
  useEffect(() => {
    const updateTooltip = () => {
      const track = store.get(currentTrackAtom);
      const text = track
        ? `${getTrackDisplayTitle(track)} — ${getTrackArtistDisplay(track)}`
        : "Sone";
      invoke("update_tray_tooltip", { text })
        .then((r) => console.log("[tray tooltip]", text, "→", r))
        .catch((e) => console.error("[tray tooltip] invoke failed:", e));
    };

    // Set tooltip for already-restored track
    updateTooltip();

    const unsub = store.sub(currentTrackAtom, updateTooltip);
    return unsub;
  }, [store]);

  // ================================================================
  //  MPRIS — push metadata & playback status to backend for D-Bus
  // ================================================================
  useEffect(() => {
    const pushMetadata = () => {
      const track = store.get(currentTrackAtom);
      if (!track) {
        invoke("update_mpris_metadata", { metadata: null }).catch(() => {});
        return;
      }
      if (store.get(currentVideoAtom)) return; // video is current → don't overwrite MPRIS with audio metadata
      const streamInfo = store.get(streamInfoAtom);
      const favoriteIds = store.get(favoriteTrackIdsAtom);
      // Track.album has no artist field; fall back to track's own artist.
      const albumArtistName = track.artist?.name || "";
      invoke("update_mpris_metadata", {
        metadata: {
          trackId: track.id,
          title: getTrackDisplayTitle(track),
          artist: getTrackArtistDiscordDisplay(track),
          album: track.album?.title || "",
          artUrl: getTidalImageUrl(track.album?.cover, 320),
          durationSecs: track.duration,
          // tidal:// so xesam:url matches advertised SupportedUriSchemes.
          // Share URL stays Discord-only via the separate quality_text path.
          url: `tidal://track/${track.id}`,
          qualityText: formatStreamQuality(streamInfo),
          albumArtist: albumArtistName || null,
          trackNumber: track.trackNumber ?? null,
          discNumber: track.volumeNumber ?? null,
          contentCreated: track.album?.releaseDate || null,
          userRating: favoriteIds.has(track.id) ? 1.0 : 0.0,
        },
      }).catch(() => {});
      // Re-push playback status — isPlayingAtom may not have changed
      // (was true before, still true after), so its subscriber won't fire
      invoke("update_mpris_playback_status", {
        isPlaying: store.get(isPlayingAtom),
      }).catch(() => {});
    };

    pushMetadata();
    const unsubTrack = store.sub(currentTrackAtom, pushMetadata);
    const unsubStream = store.sub(streamInfoAtom, pushMetadata);
    const unsubFav = store.sub(favoriteTrackIdsAtom, pushMetadata);
    return () => {
      unsubTrack();
      unsubStream();
      unsubFav();
    };
  }, [store]);

  useEffect(() => {
    const pushStatus = () => {
      const playing = store.get(currentVideoAtom)
        ? store.get(videoPlayingAtom)
        : store.get(isPlayingAtom);
      invoke("update_mpris_playback_status", {
        isPlaying: playing,
        positionSecs: getInterpolatedPosition(),
      }).catch(() => {});
    };

    pushStatus();
    const unsubPlaying = store.sub(isPlayingAtom, pushStatus);
    const unsubVideoPlaying = store.sub(videoPlayingAtom, pushStatus);
    const unsubVideo = store.sub(currentVideoAtom, pushStatus);
    return () => {
      unsubPlaying();
      unsubVideoPlaying();
      unsubVideo();
    };
  }, [store]);

  useEffect(() => {
    const push = () => {
      invoke("update_mpris_shuffle", { enabled: store.get(shuffleAtom) }).catch(
        () => {},
      );
    };
    push();
    return store.sub(shuffleAtom, push);
  }, [store]);

  useEffect(() => {
    const push = () => {
      invoke("update_mpris_loop_status", { mode: store.get(repeatAtom) }).catch(
        () => {},
      );
    };
    push();
    return store.sub(repeatAtom, push);
  }, [store]);

  useEffect(() => {
    const unlistenSeek = listen<number>("mpris:seek", async (event) => {
      try {
        const current = await invoke<number>("get_playback_position");
        const newPos = Math.max(0, current + event.payload);
        await invoke("seek_track", { positionSecs: newPos });
        notifySeek(newPos);
      } catch {}
    });
    const unlistenVolume = listen<number>("mpris:set-volume", (event) => {
      setVolume(Math.max(0, Math.min(1, event.payload)));
    });
    const unlistenShuffle = listen<boolean>("mpris:set-shuffle", (event) => {
      if (store.get(shuffleAtom) !== event.payload) {
        toggleShuffle();
      }
    });
    const unlistenLoop = listen<number>("mpris:set-loop-status", (event) => {
      store.set(repeatAtom, event.payload);
    });
    const unlistenSetPosition = listen<number>(
      "mpris:set-position",
      async (event) => {
        const pos = Math.max(0, event.payload);
        await seekTo(pos);
      },
    );
    const unlistenOpenUri = listen<string>("mpris:open-uri", (event) => {
      const url = event.payload;
      if (!url) return;
      if (!store.get(isAuthenticatedAtom)) {
        deepLinkQueueRef.current = url;
        return;
      }
      handleDeepLink(url);
    });
    return () => {
      unlistenSeek.then((fn) => fn());
      unlistenVolume.then((fn) => fn());
      unlistenShuffle.then((fn) => fn());
      unlistenLoop.then((fn) => fn());
      unlistenSetPosition.then((fn) => fn());
      unlistenOpenUri.then((fn) => fn());
    };
  }, [store, setVolume, toggleShuffle, seekTo]);

  useMprisFullscreen();
  useFullscreenEscape();
  useIdleInhibit();

  // ================================================================
  //  KEYBOARD SHORTCUTS
  //  Configurable via shortcutsAtom (see src/lib/shortcuts.ts).
  //  Action callbacks are stable; store.get() reads at call-time.
  // ================================================================
  // TV mode steps finer, like its remote volume keys.
  // In TV mode with the TV's remote setting the volume, SONE's stays put.
  const volumeOnTv = () => store.get(tvModeAtom) && store.get(tvVolumeOnTvAtom);
  const stepVolume = (dir: 1 | -1) => {
    if (volumeOnTv()) return;
    const step = store.get(tvModeAtom) ? TV_VOLUME_STEP : 0.1;
    const next = Math.round((store.get(volumeAtom) + dir * step) * 100) / 100;
    setVolume(Math.min(1, Math.max(0, next)));
  };
  const toggleEqualizer = useEqShortcut();
  useShortcuts({
    playPause: () => {
      togglePlayPause();
    },
    nextTrack: () => playNext({ explicit: true }),
    prevTrack: () => playPrevious(),
    volumeUp: () => stepVolume(1),
    volumeDown: () => stepVolume(-1),
    muteToggle: () => {
      if (!volumeOnTv()) toggleMute(store, setVolume);
    },
    likeToggle: () => {
      const track = store.get(currentTrackAtom);
      if (!track || isLocalTrack(track)) return;
      if (favoriteTrackIds.has(track.id)) {
        removeFavoriteTrack(track.id);
      } else {
        addFavoriteTrack(track.id, track);
      }
    },
    toggleShuffle,
    toggleRepeat: () => {
      store.set(repeatAtom, (store.get(repeatAtom) + 1) % 3);
    },
    focusSearch: () => {
      window.dispatchEvent(new CustomEvent("focus-search"));
    },
    refreshData: () => void refreshApp(),
    toggleExclusive: () => {
      const isExclusive = store.get(exclusiveModeAtom);
      if (isExclusive) {
        store.set(exclusiveModeAtom, false);
        if (store.get(bitPerfectAtom)) {
          setBitPerfect(false);
        }
        invoke("set_exclusive_mode", { enabled: false }).catch(() => {});
        showToast(i18n.t("common:output.exclusiveOff"));
      } else {
        store.set(exclusiveModeAtom, true);
        invoke("set_exclusive_mode", { enabled: true }).catch(() => {});
        invoke<Array<{ id: string; name: string }>>("list_audio_devices")
          .then((devices) => {
            if (!store.get(exclusiveDeviceAtom) && devices.length > 0) {
              store.set(exclusiveDeviceAtom, devices[0].id);
              invoke("set_exclusive_device", { device: devices[0].id }).catch(
                () => {},
              );
            }
          })
          .catch(() => {});
        showToast(i18n.t("common:output.exclusiveOn"));
      }
    },
    toggleBitPerfect: () => {
      const isBP = store.get(bitPerfectAtom);
      if (isBP) {
        setBitPerfect(false);
        showToast(i18n.t("common:output.bitPerfectOff"));
      } else {
        const isExclusive = store.get(exclusiveModeAtom);
        if (!isExclusive) {
          store.set(exclusiveModeAtom, true);
          invoke("set_exclusive_mode", { enabled: true }).catch(() => {});
          invoke<Array<{ id: string; name: string }>>("list_audio_devices")
            .then((devices) => {
              if (!store.get(exclusiveDeviceAtom) && devices.length > 0) {
                store.set(exclusiveDeviceAtom, devices[0].id);
                invoke("set_exclusive_device", {
                  device: devices[0].id,
                }).catch(() => {});
              }
            })
            .catch(() => {});
        }
        setBitPerfect(true);
        showToast(i18n.t("common:output.bitPerfectOn"));
      }
    },
    toggleEqualizer: () => void toggleEqualizer(),
    toggleShortcuts: () => {
      window.dispatchEvent(new CustomEvent("toggle-shortcuts"));
    },
    closeWindow: () => void getCurrentWindow().close(),
    quitApp: () => void invoke("quit_app").catch(() => {}),
  });

  // ================================================================
  //  BLOCK MIDDLE-CLICK PASTE (Linux/X11 primary selection)
  //  WebKitGTK processes the paste before mousedown reaches JS,
  //  so we also intercept the paste event triggered by middle-click.
  // ================================================================
  useEffect(() => {
    let middleDown = false;
    const onMouseDown = (e: MouseEvent) => {
      if (e.button === 1) {
        middleDown = true;
        e.preventDefault();
      }
    };
    const onPaste = (e: ClipboardEvent) => {
      if (middleDown) {
        e.preventDefault();
      }
    };
    const onMouseUp = (e: MouseEvent) => {
      if (e.button === 1) middleDown = false;
    };
    window.addEventListener("mousedown", onMouseDown, true);
    window.addEventListener("paste", onPaste, true);
    window.addEventListener("mouseup", onMouseUp, true);
    return () => {
      window.removeEventListener("mousedown", onMouseDown, true);
      window.removeEventListener("paste", onPaste, true);
      window.removeEventListener("mouseup", onMouseUp, true);
    };
  }, []);

  // ================================================================
  //  POPSTATE (browser back/forward navigation)
  // ================================================================
  useEffect(() => {
    if (!window.history.state) {
      setCurrentView(replaceView({ type: "home" }));
    }

    const handler = (event: PopStateEvent) => {
      if (!event.state) return;
      // Skip deleted playlist entries — go back further
      if (
        event.state.type === "playlist" &&
        deletedPlaylistIdsRef.current.has(event.state.playlistId)
      ) {
        const key = scrollKey(event.state);
        if (key) clearOffset(key);
        window.history.back();
        return;
      }
      // Back/forward bypasses useNavigation, so close the overlays here too.
      setDrawerOpen(false);
      setMaximized(false);
      startTransition(() => setCurrentView(event.state));
    };

    window.addEventListener("popstate", handler);
    return () => window.removeEventListener("popstate", handler);
  }, [setCurrentView, setDrawerOpen, setMaximized]);

  // ================================================================
  //  PLAYBACK POSITION INTERPOLATOR
  //  Single 2s IPC poll, synchronous reads for all consumers.
  // ================================================================
  useEffect(() => {
    initPositionInterpolator(store, isPlayingAtom, currentTrackAtom);
    return () => destroyPositionInterpolator();
  }, [store]);

  return null;
}
