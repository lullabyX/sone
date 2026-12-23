import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { act, fireEvent, screen, within } from "@testing-library/react";
import { currentTrackAtom, playbackSourceAtom } from "../../atoms/playback";
import { saveForLaterKeysAtom } from "../../atoms/saveForLater";
import { tvSearchQueryAtom } from "../../atoms/tv";
import i18n from "../../i18n";
import { fetchCachedImageUrl } from "../TidalImage";
import TvArtistScreen from "./TvArtistScreen";
import TvCollection from "./TvCollection";
import { fieldLabel } from "./tvFields";
import TvFeedScreen from "./TvFeedScreen";
import TvNowPlaying from "./TvNowPlaying";
import TvPageScreen from "./TvPageScreen";
import TvSearch from "./TvSearch";
import TvSearchResultsScreen from "./TvSearchResultsScreen";
import { signalPathMenu } from "./tvSignalPath";
import {
  mkTrack,
  mockInvoke,
  rawPlaylistItem,
  renderTv,
  savedPage,
  setupTvTest,
  signedIn,
  withQueue,
} from "./tvTestUtils";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("../TidalImage", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../TidalImage")>()),
  fetchCachedImageUrl: vi.fn(() => new Promise(() => {})),
}));
const api = vi.hoisted(() => ({
  getArtistPage: vi.fn(),
  getFavoriteAlbums: vi.fn(),
  getFavoriteArtists: vi.fn(),
  getFavoriteMixes: vi.fn(),
  getFavoriteVideos: vi.fn(),
  getFeed: vi.fn(),
  getPageSection: vi.fn(),
  getPlaylistFolders: vi.fn(),
  getSaveForLaterPage: vi.fn(),
  markFeedSeen: vi.fn(),
  searchTidal: vi.fn(),
}));
vi.mock("../../api/tidal", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../api/tidal")>()),
  ...api,
}));

setupTvTest();

const german = () => act(() => i18n.changeLanguage("de"));

const GERMAN = {
  common: {
    explore: "Entdecken",
    feed: "Neuigkeiten",
    lovedTracks: "Lieblingstitel",
    media: { album: "Album (de)", artist: "Künstler", tracks: "Titel" },
    playlistCount: { tracks_one: "{{count}} Lied", tracks_other: "" },
    radio: { artistTitle: "Radio zu {{artist}}" },
    saveForLater: { page: "Für später" },
  },
  browse: { feed: { thisMonth: "Diesen Monat" } },
  library: { artist: { radio: "Künstlerradio" } },
  player: {
    playingFrom: "Aus <name>{{name}}</name>",
    signalPath: { verdict: { pristine: "Unverändert" } },
  },
  tv: {
    nothingPlaying: "Nichts läuft",
    prompt: { edit: "Bearbeiten" },
    nowPlaying: { seek: "Spulen" },
  },
};

beforeEach(() => {
  for (const m of Object.values(api)) m.mockReset();
  mockInvoke({});
  for (const [ns, texts] of Object.entries(GERMAN))
    i18n.addResourceBundle("de", ns, texts);
});
afterEach(async () => {
  await act(() => i18n.changeLanguage("en"));
  for (const ns of Object.keys(GERMAN)) i18n.removeResourceBundle("de", ns);
});

const artistPage = (over = {}) => ({
  artistName: "X",
  topTracks: [],
  sections: [],
  radioMixId: "m",
  ...over,
});

it("an artist radio is saved in English with what it is based on", async () => {
  api.getArtistPage.mockResolvedValue(artistPage());
  await german();
  const { nav } = renderTv(<TvArtistScreen view={{ type: "artist", id: 9 }} />);
  fireEvent.click(await screen.findByRole("button", { name: "Künstlerradio" }));
  expect(nav.push).toHaveBeenCalledWith({
    type: "mix",
    mixId: "m",
    title: "X Radio",
    mixType: "ARTIST_MIX",
    radioOf: { kind: "artist", name: "X" },
  });
});

it("an artist without a name is shown translated and played in English", async () => {
  const tracks = [mkTrack(1)];
  api.getArtistPage.mockResolvedValue(
    artistPage({
      artistName: "",
      topTracks: tracks,
      sections: [{ type: "TRACK_LIST", title: "Top", items: tracks }],
    }),
  );
  await german();
  const { nav } = renderTv(<TvArtistScreen view={{ type: "artist", id: 9 }} />);
  expect(await screen.findByRole("heading", { name: "Künstler" })).toBeTruthy();
  fireEvent.click(screen.getByText("T1").closest("button")!);
  expect(vi.mocked(nav.playSource).mock.lastCall![0].meta.name).toBe("Artist");
});

it("an artist with one follower has the singular", async () => {
  api.getArtistPage.mockResolvedValue(artistPage({ followers: 1 }));
  renderTv(<TvArtistScreen view={{ type: "artist", id: 9 }} />);
  expect(await screen.findByText("1 follower")).toBeTruthy();
});

it("a feed queue has the same id and name in every language", async () => {
  api.markFeedSeen.mockResolvedValue(undefined);
  api.getFeed.mockResolvedValue({
    items: [
      {
        kind: "album",
        activityType: "NEW_ALBUM_RELEASE",
        occurredAt: new Date().toISOString(),
        seen: true,
        item: { id: 1, title: "LP", cover: "c" },
      },
    ],
  });
  await german();
  const { nav } = renderTv(<TvFeedScreen />, { store: signedIn(42) });
  expect(
    await screen.findByRole("heading", { name: "Diesen Monat" }),
  ).toBeTruthy();
  expect(screen.getByRole("heading", { name: "Neuigkeiten" })).toBeTruthy();
  fireEvent.click(screen.getByText("LP").closest("button")!);
  expect(vi.mocked(nav.run).mock.lastCall![1]).toMatchObject({
    id: "feed:thisMonth",
    name: "Feed",
  });
});

it("a page's queue keeps the name it is given", async () => {
  api.getPageSection.mockResolvedValue({
    sections: [{ title: "", sectionType: "TRACK_LIST", items: [mkTrack(1)] }],
  });
  const { nav } = renderTv(
    <TvPageScreen title="Entdecken" queueName="Explore" apiPath="p" all />,
  );
  fireEvent.click((await screen.findByText("T1")).closest("button")!);
  expect(vi.mocked(nav.run).mock.lastCall![1]!.name).toBe("Explore");
});

it("the collection follows a language change without loading again", async () => {
  const none = { items: [], totalNumberOfItems: 0 };
  api.getFavoriteAlbums.mockResolvedValue(none);
  api.getFavoriteArtists.mockResolvedValue(none);
  api.getFavoriteMixes.mockResolvedValue(none);
  api.getFavoriteVideos.mockResolvedValue([]);
  const playlist = rawPlaylistItem("p", "Mine");
  Object.assign(playlist.data!, { numberOfTracks: 1 });
  api.getPlaylistFolders.mockResolvedValue({
    items: [playlist],
    totalNumberOfItems: 1,
    cursor: null,
  });
  api.getSaveForLaterPage.mockResolvedValue(
    savedPage([["albums", "2", "Record"]]),
  );
  const store = signedIn(42);
  store.set(saveForLaterKeysAtom, new Set());
  renderTv(<TvCollection />, { store });
  expect(await screen.findByText("1 Track")).toBeTruthy();
  expect(screen.getByText("Album")).toBeTruthy();

  await german();
  expect(screen.getByText("1 Lied")).toBeTruthy();
  expect(screen.getByText("Album (de)")).toBeTruthy();
  expect(screen.getByText("Lieblingstitel")).toBeTruthy();
  expect(screen.getByRole("heading", { name: "Für später" })).toBeTruthy();
  expect(api.getPlaylistFolders).toHaveBeenCalledOnce();
});

const results = {
  tracks: [mkTrack(1)],
  artists: [],
  albums: [],
  playlists: [],
  videos: [],
};

it("search rows are translated, their queue keeps the English name", async () => {
  api.searchTidal.mockResolvedValue(results);
  const store = signedIn(42);
  store.set(tvSearchQueryAtom, "x");
  await german();
  const { nav } = renderTv(<TvSearch />, { store });
  const row = (await screen.findByRole("heading", { name: "Titel" })).closest(
    "section",
  )!;
  fireEvent.click(within(row).getByText("T1").closest("button")!);
  expect(vi.mocked(nav.run).mock.lastCall![1]).toMatchObject({
    id: "x",
    name: "Search: x",
  });
});

it("a page of search results follows a language change", async () => {
  api.searchTidal.mockResolvedValue(results);
  renderTv(<TvSearchResultsScreen query="x" what="tracks" />);
  expect(await screen.findByRole("heading", { name: "Tracks" })).toBeTruthy();
  await german();
  expect(screen.getByRole("heading", { name: "Titel" })).toBeTruthy();
  expect(api.searchTidal).toHaveBeenCalledOnce();
});

it("Now Playing follows a language change and keeps its backdrop", async () => {
  const size = (side: "clientWidth" | "clientHeight") =>
    vi.spyOn(HTMLCanvasElement.prototype, side, "get").mockReturnValue(100);
  const sizes = [size("clientWidth"), size("clientHeight")];
  const store = withQueue([], mkTrack(1));
  store.set(playbackSourceAtom, {
    type: "favorites",
    id: "favorites",
    name: "Loved Tracks",
    tracks: [],
  });
  renderTv(<TvNowPlaying />, { store });
  const from = screen.getByRole("button", {
    name: "Playing from Loved Tracks",
  });
  const bakes = vi.mocked(fetchCachedImageUrl).mock.calls.length;
  expect(bakes).toBeGreaterThan(0);

  await german();
  expect(from.textContent).toBe("Aus Lieblingstitel");
  expect(screen.getByRole("slider", { name: "Spulen" })).toBeTruthy();
  expect(vi.mocked(fetchCachedImageUrl).mock.calls.length).toBe(bakes);

  act(() => store.set(currentTrackAtom, null));
  expect(screen.getByText("Nichts läuft")).toBeTruthy();
  sizes.forEach((s) => s.mockRestore());
});

it("the signal path and an unlabelled field's prompt are translated", async () => {
  await german();
  expect(signalPathMenu(null, null, null).verdict!.headline).toBe(
    "Nichts läuft",
  );
  expect(fieldLabel(document.createElement("input"))).toBe("Bearbeiten");
});
