import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { act, fireEvent, screen } from "@testing-library/react";
import { favoriteTrackIdsAtom } from "../../atoms/favorites";
import { pagesVersionAtom } from "../../atoms/language";
import { saveForLaterKeysAtom } from "../../atoms/saveForLater";
import i18n from "../../i18n";
import type { TvView } from "./tvItems";
import { artistsMenu } from "./tvMenu";
import TvListScreen from "./TvListScreen";
import { TvRow } from "./TvParts";
import TvTrackListScreen from "./TvTrackListScreen";
import {
  deferred,
  mkTrack,
  mockInvoke,
  renderMenuHost,
  renderTv,
  savedPage,
  setupTvTest,
  signedIn,
} from "./tvTestUtils";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
const api = vi.hoisted(() => ({
  getFavoriteAlbums: vi.fn(),
  getFavoriteTracks: vi.fn(),
  getPlaylistFolders: vi.fn(),
  getMixItems: vi.fn(),
  getSaveForLaterPage: vi.fn(),
}));
vi.mock("../../api/tidal", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../api/tidal")>()),
  ...api,
}));

setupTvTest();

const german = () => act(() => i18n.changeLanguage("de"));

beforeEach(() => {
  for (const m of Object.values(api)) m.mockReset();
  mockInvoke({});
  i18n.addResourceBundle("de", "common", {
    lovedTracks: "Lieblingstitel",
    tracksLoadFailed: "Titel nicht geladen",
    media: {
      artist: "Künstler",
      album: "Album (de)",
      albums: "Alben",
      track: "Titel",
    },
    count: { tracks_one: "{{count}} Titel", tracks_other: "{{count}} Titel" },
    radio: {
      trackRadio: "Titelradio",
      trackTitle: "Radio zu {{track}}",
      basedOn: "Basiert auf {{artist}}",
    },
    saveForLater: { page: "Für später" },
  });
  i18n.addResourceBundle("de", "tv", {
    menu: { trackRadio: "Titelradio" },
    sortedBy: { dateAdded: "Sortiert: Hinzugefügt" },
  });
});
afterEach(async () => {
  await act(() => i18n.changeLanguage("en"));
  i18n.removeResourceBundle("de", "common");
  i18n.removeResourceBundle("de", "tv");
});

const mix = (over = {}) => ({
  mixId: "m",
  mixType: "TRACK_MIX",
  title: "Server title",
  subtitle: null,
  image: null,
  tracks: [mkTrack(1)],
  ...over,
});

it("a track radio is saved in English and shown in the app's language", async () => {
  await german();
  const { ref, onNavigate } = renderMenuHost();
  await act(async () => {
    await ref
      .current!.trackMenu(mkTrack(1, { mixes: { TRACK_MIX: "m" } }))
      .items.find((i) => i.label === "Titelradio")!.onSelect!();
  });
  const view = onNavigate.mock.lastCall![0] as Extract<TvView, { type: "mix" }>;
  expect(view.title).toBe("T1 Radio");

  api.getMixItems.mockResolvedValue(mix());
  const { nav } = renderTv(<TvTrackListScreen view={view} />);
  expect(await screen.findByText("Radio zu T1")).toBeTruthy();
  expect(screen.getByText(/^Basiert auf A1/)).toBeTruthy();
  fireEvent.click(document.querySelector('[data-control="play"]')!);
  expect(vi.mocked(nav.playSource).mock.lastCall![0].meta).toMatchObject({
    name: "T1 Radio",
    radioOf: { kind: "track", name: "T1", artistName: "A1" },
  });
});

it("a radio keeps the subtitle its page came with", async () => {
  api.getMixItems.mockResolvedValue(mix({ subtitle: "A1, A2 and more" }));
  renderTv(
    <TvTrackListScreen
      view={{
        type: "mix",
        mixId: "m",
        title: "T1 Radio",
        radioOf: { kind: "track", name: "T1", artistName: "A1" },
      }}
    />,
  );
  expect(await screen.findByText(/^A1, A2 and more/)).toBeTruthy();
  expect(screen.queryByText(/Based on/)).toBeNull();
});

it("a mix shows the title it loads after a language switch", async () => {
  api.getMixItems.mockResolvedValue(mix({ mixType: "DISCOVERY_MIX" }));
  const view: TvView = { type: "mix", mixId: "m", title: "Card title" };
  const { unmount } = renderTv(<TvTrackListScreen view={view} />);
  expect(await screen.findByText("Card title")).toBeTruthy();
  unmount();

  const store = signedIn(42);
  store.set(pagesVersionAtom, 1);
  renderTv(<TvTrackListScreen view={view} />, { store });
  expect(await screen.findByText("Server title")).toBeTruthy();
});

it("Loved Tracks follows a language change without loading again", async () => {
  api.getFavoriteTracks.mockResolvedValue({
    items: [mkTrack(1)],
    totalNumberOfItems: 1,
  });
  const store = signedIn(42);
  store.set(favoriteTrackIdsAtom, new Set([1]));
  const { nav } = renderTv(<TvTrackListScreen view={{ type: "favorites" }} />, {
    store,
  });
  expect(await screen.findByText("Loved Tracks")).toBeTruthy();
  expect(screen.getByText("1 track")).toBeTruthy();

  await german();
  expect(screen.getByText("Lieblingstitel")).toBeTruthy();
  expect(screen.getByText("1 Titel")).toBeTruthy();
  expect(screen.getByText("Sortiert: Hinzugefügt")).toBeTruthy();
  expect(api.getFavoriteTracks).toHaveBeenCalledOnce();
  fireEvent.click(document.querySelector('[data-control="play"]')!);
  expect(vi.mocked(nav.playSource).mock.lastCall![0].meta.name).toBe(
    "Loved Tracks",
  );
});

it("Save for Later follows a language change, its queue keeps the English name", async () => {
  api.getSaveForLaterPage.mockResolvedValue(
    savedPage([
      ["tracks", "1", "Song"],
      ["albums", "2", "Record"],
    ]),
  );
  const store = signedIn(42);
  store.set(saveForLaterKeysAtom, new Set());
  const { nav } = renderTv(
    <TvListScreen title="Save for Later" source={{ kind: "saveForLater" }} />,
    { store },
  );
  expect(await screen.findByText("Album")).toBeTruthy();

  await german();
  expect(screen.getByRole("heading", { name: "Für später" })).toBeTruthy();
  expect(screen.getByText("Album (de)")).toBeTruthy();
  expect(screen.getByText("Titel")).toBeTruthy();
  expect(api.getSaveForLaterPage).toHaveBeenCalledOnce();
  fireEvent.click(screen.getByText("Song").closest("button")!);
  expect(vi.mocked(nav.run).mock.lastCall![1]).toMatchObject({
    id: "save-for-later",
    name: "Save for Later",
  });
});

it("a collection list shows its own title, a folder its name", async () => {
  const empty = { items: [], totalNumberOfItems: 0, cursor: null };
  api.getFavoriteAlbums.mockResolvedValue(empty);
  api.getPlaylistFolders.mockResolvedValue(empty);
  await german();
  const { unmount } = renderTv(
    <TvListScreen
      title="Albums"
      source={{ kind: "collection", what: "albums" }}
    />,
    { store: signedIn(42) },
  );
  expect(await screen.findByRole("heading", { name: "Alben" })).toBeTruthy();
  unmount();
  renderTv(
    <TvListScreen
      title="Road"
      source={{ kind: "collection", what: "playlists", folderId: "f" }}
    />,
    { store: signedIn(42) },
  );
  expect(await screen.findByRole("heading", { name: "Road" })).toBeTruthy();
});

it("a row's queue is not named after its translated title", () => {
  const track = mkTrack(1);
  const { nav } = renderTv(
    <TvRow
      title="Row"
      entries={[
        {
          key: "track:1",
          title: "Song",
          subtitle: "",
          image: "",
          action: { kind: "playTrack", track },
        },
      ]}
    />,
  );
  fireEvent.click(screen.getByText("Song").closest("button")!);
  expect(vi.mocked(nav.run).mock.lastCall![1]!.id).toBeUndefined();
});

it("a menu opened after another doesn't show its artist pictures", async () => {
  URL.createObjectURL = () => "blob:first";
  const second = deferred<ArrayBuffer>();
  mockInvoke({
    get_image_bytes: ({ url }: { url: string }) =>
      url.includes("/aa/") ? new ArrayBuffer(1) : second.promise,
  });
  const { ref } = renderMenuHost();
  const open = (id: number, picture: string) =>
    act(async () =>
      ref.current!.open(
        artistsMenu("Artists", [{ id, name: `A${id}`, picture }], () => {}),
      ),
    );
  const picture = () => screen.getByRole("menuitem").querySelector("img");
  await open(1, "aa");
  expect(picture()?.getAttribute("src")).toBe("blob:first");
  await open(2, "bb");
  expect(picture()).toBeNull();
});

it("the menu of an artist without a name is headed in the app's language", async () => {
  await german();
  const { ref, onNavigate } = renderMenuHost();
  const menu = ref.current!.mediaMenu({
    type: "artist",
    id: 9,
    name: "Artist",
  });
  expect(menu.title).toBe("Künstler");
  await act(async () => {
    await menu.items[menu.items.length - 1].onSelect!();
  });
  expect(onNavigate.mock.lastCall![0]).toMatchObject({
    type: "artist",
    name: "Artist",
  });
});
