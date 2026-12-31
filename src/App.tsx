import { Fragment, useEffect, type ReactNode } from "react";
import Layout from "./components/Layout";
import TitleBar from "./components/TitleBar";
import ResizeEdges from "./components/ResizeEdges";
import Home from "./components/Home";
import AlbumView from "./components/AlbumView";
import PlaylistView from "./components/PlaylistView";
import FavoritesView from "./components/FavoritesView";
import SearchView from "./components/SearchView";
import ViewAllPage from "./components/ViewAllPage";
import ArtistPage from "./components/ArtistPage";
import ArtistTracksPage from "./components/ArtistTracksPage";
import ProfilePage from "./components/ProfilePage";
import ProfilePlaylistsPage from "./components/ProfilePlaylistsPage";
import MixPage from "./components/MixPage";
import ExplorePage from "./components/ExplorePage";
import ExploreSubPage from "./components/ExploreSubPage";
import FeedPage from "./components/FeedPage";
import LibraryViewAll from "./components/LibraryViewAll";
import SaveForLaterPage from "./components/SaveForLaterPage";
import LocalPage from "./components/local/LocalPage";
import LocalAlbumPage from "./components/local/LocalAlbumPage";
import Login from "./components/Login";
import TvApp from "./components/tv/TvApp";
import { AppInitializer } from "./components/AppInitializer";
import ProxyNoticeBanner from "./components/ProxyNoticeBanner";
import RenderTrialDialog from "./components/RenderTrialDialog";
import TooltipLayer from "./components/TooltipLayer";
import VideoPlayer from "./components/VideoPlayer";
import { useAuth } from "./hooks/useAuth";
import { useLanguageSync } from "./hooks/useLanguageSync";
import { useNavigation } from "./hooks/useNavigation";
import { useAtomValue, useSetAtom } from "jotai";
import { currentViewAtom } from "./atoms/navigation";
import { isAuthCheckingAtom, isAuthenticatedAtom } from "./atoms/auth";
import { pagesVersionAtom } from "./atoms/language";
import { currentVideoAtom } from "./atoms/video";
import { decorationsAtom, hideTitleBarAtom } from "./atoms/ui";
import { tvModeAtom } from "./atoms/tv";
import { ToastProvider } from "./contexts/ToastContext";
import { useTheme } from "./hooks/useTheme";
import { useZoom } from "./hooks/useZoom";
import { useTvLaunch } from "./hooks/useTvLaunch";
import TvLogin from "./components/tv/TvLogin";
import TvShell from "./components/tv/TvShell";
import TvCrashScreen from "./components/tv/TvCrashScreen";
import { TvSpinner } from "./components/tv/TvParts";
import ErrorBoundary from "./components/ErrorBoundary";
import "./App.css";

function AppChrome({ children }: { children: ReactNode }) {
  const nativeChrome = useAtomValue(decorationsAtom);
  const hideTitleBar = useAtomValue(hideTitleBarAtom);
  return (
    <div className="relative flex flex-col h-full w-full overflow-hidden">
      {!nativeChrome && !hideTitleBar && <TitleBar />}
      {/* Above `children`, so it is rendered on the login screen too. A proxy
          that is blocked, or that swallows every request, refuses the login
          itself, and Settings is behind the login — this bar is the only way
          back out. */}
      <ProxyNoticeBanner />
      <div className="flex-1 min-h-0 overflow-hidden">{children}</div>
      {!nativeChrome && <ResizeEdges top={4} bottom={4} left={4} right={2} />}
    </div>
  );
}

function AppContent() {
  const { isAuthenticated } = useAuth();
  const isAuthChecking = useAtomValue(isAuthCheckingAtom);
  const { navigateHome, navigateToExplore } = useNavigation();
  const currentView = useAtomValue(currentViewAtom);
  const pagesVersion = useAtomValue(pagesVersionAtom);
  const tvMode = useAtomValue(tvModeAtom);
  const setTvMode = useSetAtom(tvModeAtom);

  // Every TV branch has TvShell as its root, so it stays mounted across
  // sign-in and sign-out. "Exit TV mode" on the crash screen leaves TV mode.
  if (tvMode) {
    return (
      <TvShell>
        {isAuthChecking ? (
          <TvSpinner />
        ) : !isAuthenticated ? (
          <ErrorBoundary
            key="tv-login"
            onGoHome={() => setTvMode(false)}
            fallback={(a) => (
              <TvCrashScreen onReload={a.reload} onExit={a.goHome} />
            )}
          >
            <TvLogin />
          </ErrorBoundary>
        ) : (
          <ErrorBoundary
            key="tv-app"
            onGoHome={() => setTvMode(false)}
            fallback={(a) => (
              <TvCrashScreen onReload={a.reload} onExit={a.goHome} />
            )}
          >
            <TvApp />
          </ErrorBoundary>
        )}
      </TvShell>
    );
  }

  if (isAuthChecking) {
    return (
      <AppChrome>
        <div className="flex h-full w-full items-center justify-center bg-th-background">
          <div className="h-8 w-8 animate-spin rounded-full border-2 border-th-accent border-t-transparent" />
        </div>
      </AppChrome>
    );
  }

  if (!isAuthenticated) {
    return (
      <AppChrome>
        <Login />
      </AppChrome>
    );
  }

  const renderView = () => {
    switch (currentView.type) {
      case "album":
        return (
          <AlbumView
            key={currentView.albumId}
            albumId={currentView.albumId}
            albumInfo={currentView.albumInfo}
            onBack={navigateHome}
          />
        );
      case "playlist":
        return (
          <PlaylistView
            key={currentView.playlistId}
            playlistId={currentView.playlistId}
            playlistInfo={currentView.playlistInfo}
            onBack={navigateHome}
          />
        );
      case "favorites":
        return <FavoritesView onBack={navigateHome} />;
      case "search":
        return (
          <SearchView
            key={currentView.query}
            query={currentView.query}
            initialTab={currentView.tab}
            onBack={navigateHome}
          />
        );
      case "viewAll":
        return (
          <ViewAllPage
            key={currentView.apiPath}
            title={currentView.title}
            apiPath={currentView.apiPath}
            artistId={currentView.artistId}
            onBack={navigateHome}
          />
        );
      case "artist":
        return (
          <ArtistPage
            key={currentView.artistId}
            artistId={currentView.artistId}
            artistInfo={currentView.artistInfo}
            onBack={navigateHome}
          />
        );
      case "artistTracks":
        return (
          <ArtistTracksPage
            key={currentView.artistId}
            artistId={currentView.artistId}
            artistName={currentView.artistName}
          />
        );
      case "mix":
        return (
          <MixPage
            key={currentView.mixId}
            mixId={currentView.mixId}
            mixInfo={currentView.mixInfo}
            onBack={navigateHome}
          />
        );
      case "profile":
        return <ProfilePage onBack={navigateHome} />;
      case "profilePlaylists":
        return (
          <ProfilePlaylistsPage
            playlists={currentView.playlists}
            profileName={currentView.profileName}
          />
        );
      case "explore":
        return <ExplorePage />;
      case "feed":
        return <FeedPage />;
      case "explorePage":
        return (
          <ExploreSubPage
            key={currentView.apiPath}
            apiPath={currentView.apiPath}
            title={currentView.title}
            onBack={navigateToExplore}
          />
        );
      case "libraryViewAll":
        return (
          <LibraryViewAll
            key={`${currentView.libraryType}:${currentView.folderId ?? "root"}`}
            libraryType={currentView.libraryType}
            folderId={currentView.folderId}
            folderName={currentView.folderName}
          />
        );
      case "saveForLater":
        return <SaveForLaterPage />;
      case "local":
        // A new entry can ask for another tab, which is read on mount.
        return <LocalPage key={currentView.__navId} />;
      case "localAlbum":
        return (
          <LocalAlbumPage
            key={currentView.albumId}
            albumId={currentView.albumId}
          />
        );
      case "home":
      default:
        return <Home />;
    }
  };

  const resetKey = JSON.stringify(currentView);

  return (
    <Layout>
      <ErrorBoundary resetKey={resetKey} onGoHome={navigateHome}>
        <Fragment key={pagesVersion}>{renderView()}</Fragment>
      </ErrorBoundary>
    </Layout>
  );
}

// One player for both layouts, so turning TV mode on or off never remounts
// it and the video carries on where it was.
function AppVideo() {
  const isAuthenticated = useAtomValue(isAuthenticatedAtom);
  const currentVideo = useAtomValue(currentVideoAtom);
  return isAuthenticated && currentVideo ? <VideoPlayer /> : null;
}

function App() {
  useZoom();
  useTheme();
  useTvLaunch();
  useLanguageSync();

  // Disable the default browser/webview context menu globally
  useEffect(() => {
    const handler = (e: MouseEvent) => e.preventDefault();
    document.addEventListener("contextmenu", handler);
    return () => document.removeEventListener("contextmenu", handler);
  }, []);

  return (
    <ToastProvider>
      <AppInitializer />
      <TooltipLayer />
      {/* Outside AppContent so the login screen and the app share one mount. */}
      <RenderTrialDialog />
      <AppContent />
      <AppVideo />
    </ToastProvider>
  );
}

export default App;
