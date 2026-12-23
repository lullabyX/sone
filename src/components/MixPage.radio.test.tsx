import { afterEach, beforeEach, expect, it, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { Provider } from "jotai";
import { ToastProvider } from "../contexts/ToastContext";
import { pagesVersionAtom } from "../atoms/language";
import { optimisticFavoriteMixesAtom } from "../atoms/favorites";
import { manualQueueAtom, playbackSourceAtom } from "../atoms/playback";
import i18n from "../i18n";
import type { RadioOf } from "../types";
import { mkTrack, signedIn } from "./tv/tvTestUtils";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => Promise.resolve(undefined)),
}));
vi.mock("../hooks/useNavigation", () => ({
  useNavigation: () => ({
    navigateToAlbum: vi.fn(),
    navigateToArtist: vi.fn(),
  }),
}));
const api = vi.hoisted(() => ({
  getMixItems: vi.fn(),
  fetchMediaTracks: vi.fn(),
}));
vi.mock("../api/tidal", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../api/tidal")>()),
  ...api,
}));

import MixPage from "./MixPage";

const trackRadio: RadioOf = { kind: "track", name: "Song", artistName: "Band" };

async function open(radioOf?: RadioOf, languageSwitched = false) {
  const store = signedIn(42);
  if (languageSwitched) store.set(pagesVersionAtom, 1);
  render(
    <Provider store={store}>
      <ToastProvider>
        <MixPage
          mixId="mix-1"
          mixInfo={{
            title: "Song Radio",
            subtitle: "Based on Band",
            mixType: "TRACK_MIX",
            radioOf,
          }}
          onBack={vi.fn()}
        />
      </ToastProvider>
    </Provider>,
  );
  await screen.findByRole("heading", { level: 1 });
  return store;
}
const heading = () =>
  screen.getByRole("heading", { level: 1 }).textContent ?? "";

beforeEach(() => {
  localStorage.clear();
  // No artist on the track, so the page shows the subtitle.
  api.fetchMediaTracks.mockResolvedValue([mkTrack(2)]);
  api.getMixItems.mockResolvedValue({
    tracks: [mkTrack(1, { artist: undefined, artists: undefined })],
    mixType: "TRACK_MIX",
  });
  i18n.addResourceBundle("de", "common", {
    play: "Abspielen",
    shufflePlay: "Zufällig",
    addedToQueue: "„{{title}}“ hinzugefügt",
    radio: {
      trackRadio: "Titelradio",
      trackTitle: "Radio zu „{{track}}“",
      artistTitle: "Radio von {{artist}}",
      basedOn: "Basierend auf {{artist}}",
    },
  });
});
afterEach(async () => {
  cleanup();
  await act(() => i18n.changeLanguage("en"));
  i18n.removeResourceBundle("de", "common");
});

it("translates the heading and saves the English title", async () => {
  await act(() => i18n.changeLanguage("de"));
  const store = await open(trackRadio);
  expect(heading()).toBe("Radio zu „Song“");
  expect(screen.getByText("Basierend auf Band")).toBeTruthy();
  expect(screen.getByText("Titelradio")).toBeTruthy();

  await act(async () => {
    fireEvent.click(screen.getByText("Abspielen"));
  });
  expect(store.get(playbackSourceAtom)).toMatchObject({
    type: "radio",
    name: "Song Radio",
    subtitle: "Based on Band",
    radioOf: trackRadio,
  });

  store.set(playbackSourceAtom, null);
  await act(async () => {
    fireEvent.click(screen.getByText("Zufällig"));
  });
  expect(store.get(playbackSourceAtom)).toMatchObject({
    name: "Song Radio",
    radioOf: trackRadio,
  });

  await act(async () => {
    fireEvent.click(screen.getByRole("button", { name: "Favorite mix" }));
  });
  expect(store.get(optimisticFavoriteMixesAtom)[0]).toMatchObject({
    title: "Song Radio",
    subTitle: "Based on Band",
  });
});

it("translates the messages of its menu and plays the radio with the English title", async () => {
  i18n.addResourceBundle("de", "menus", {
    addToPlayQueue: "In die Warteschlange",
    media: { playNow: "Jetzt abspielen" },
  });
  await act(() => i18n.changeLanguage("de"));
  const store = await open(trackRadio);
  const choose = async (label: string) => {
    fireEvent.click(screen.getAllByRole("button", { name: "More options" })[0]);
    await act(async () => {
      fireEvent.click(screen.getByText(label));
    });
  };

  await choose("In die Warteschlange");
  expect(screen.getByText("„Radio zu „Song““ hinzugefügt")).toBeTruthy();
  expect(store.get(manualQueueAtom)[0]).toMatchObject({
    _source: { name: "Song Radio", radioOf: trackRadio },
  });

  await choose("Jetzt abspielen");
  expect(store.get(playbackSourceAtom)).toMatchObject({
    name: "Song Radio",
    radioOf: trackRadio,
  });
  i18n.removeResourceBundle("de", "menus");
});

it("follows a language change while open", async () => {
  await open({ kind: "artist", name: "Band" });
  expect(heading()).toBe("Band Radio");
  await act(() => i18n.changeLanguage("de"));
  expect(heading()).toBe("Radio von Band");
});

it("shows the saved title when it isn't known what the radio is based on", async () => {
  await act(() => i18n.changeLanguage("de"));
  await open();
  expect(heading()).toBe("Song Radio");
  expect(screen.getByText("Based on Band")).toBeTruthy();
});

it("prefers the loaded title and subtitle after a language switch", async () => {
  api.getMixItems.mockResolvedValue({
    tracks: [mkTrack(1, { artist: undefined, artists: undefined })],
    title: "Mein Mix",
    subtitle: "Band und mehr",
  });
  await open();
  expect(heading()).toBe("Song Radio");
  expect(screen.getByText("Based on Band")).toBeTruthy();
  cleanup();

  await open(undefined, true);
  expect(heading()).toBe("Mein Mix");
  expect(screen.getByText("Band und mehr")).toBeTruthy();
  cleanup();

  await open(trackRadio, true);
  expect(heading()).toBe("Song Radio");
});

it("keeps the card's title when none came after a language switch", async () => {
  await open(undefined, true);
  expect(heading()).toBe("Song Radio");
});
