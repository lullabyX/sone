import { afterEach, beforeEach, expect, it, onTestFinished, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { Provider } from "jotai";
import type { ReactNode } from "react";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/api/event", () => ({
  emit: vi.fn(async () => {}),
  listen: vi.fn(async () => () => {}),
}));
vi.mock("./components/TooltipLayer", () => ({ default: () => null }));
vi.mock("./components/RenderTrialDialog", () => ({ default: () => null }));
vi.mock("./components/Sidebar", () => ({ default: () => null }));
vi.mock("./components/PlayerBar", () => ({ default: () => null }));
vi.mock("./components/NowPlayingDrawer", () => ({ default: () => null }));
vi.mock("./components/TitleBar", () => ({ default: () => null }));
vi.mock("./components/ResizeEdges", () => ({ default: () => null }));
vi.mock("./components/MaximizedPlayer", () => ({ default: () => null }));
vi.mock("./components/AppInitializer", () => ({ AppInitializer: () => null }));
vi.mock("./components/tv/TvShell", () => ({
  default: ({ children }: { children: ReactNode }) => <>{children}</>,
}));
vi.mock("./components/tv/TvNowPlaying", () => ({ default: () => null }));
vi.mock("./components/tv/TvAbout", () => ({ TvAboutSection: () => null }));
vi.mock("./hooks/useMiniplayerEmitter", () => ({
  useMiniplayerEmitter: () => {},
}));
vi.mock("./hooks/useTheme", () => ({ useTheme: () => {} }));
vi.mock("./hooks/useZoom", () => ({ useZoom: () => {} }));
vi.mock("./hooks/useTvLaunch", () => ({ useTvLaunch: () => {} }));
vi.mock("./hooks/useAuth", () => ({
  useAuth: () => ({ isAuthenticated: true, userName: "Ann", logout: vi.fn() }),
}));
// Settings opens from the header, beside the page.
vi.mock("./components/Header", async () => {
  const { default: LanguageSection } =
    await import("./components/settings/LanguageSection");
  return { default: () => <LanguageSection /> };
});

import App from "./App";
import { clearCache } from "./api/tidal";
import { isAuthCheckingAtom } from "./atoms/auth";
import {
  currentTrackAtom,
  isPlayingAtom,
  playbackSourceAtom,
  queueAtom,
} from "./atoms/playback";
import { currentViewAtom } from "./atoms/navigation";
import { tvModeAtom } from "./atoms/tv";
import {
  mkTrack,
  pressKey,
  setupTvTest,
  signedIn,
  stubLayout,
} from "./components/tv/tvTestUtils";
import { __resetHomeFeedForTests } from "./hooks/useHomeFeed";
import i18n from "./i18n";
import { applyLanguage } from "./i18n/applyLanguage";
import { setTestLanguages } from "./i18n/testLanguages";
import type { AppView } from "./types";

setupTvTest();

let backend = "en";
const TITLES: Record<string, string> = {
  en: "Songs for you",
  de: "Songs für dich",
};
const EXPLORE_TITLES: Record<string, string> = {
  en: "New songs",
  de: "Neue Titel",
};
const homePage = () => ({
  home: {
    tabs: [],
    sections: [
      {
        title: TITLES[backend],
        sectionType: "TRACK_LIST",
        items: [mkTrack(1), mkTrack(2), mkTrack(3)],
        hasMore: false,
      },
    ],
  },
  isStale: false,
});
const PAGE_TITLES: Record<string, string> = {
  en: "All new songs",
  de: "Alle neuen Titel",
};
const explorePage = () => ({
  title: PAGE_TITLES[backend],
  sections: [
    {
      title: EXPLORE_TITLES[backend],
      sectionType: "TRACK_LIST",
      items: [mkTrack(7), mkTrack(8)],
    },
  ],
});
const calls = (command: string) =>
  invoke.mock.calls.filter(([cmd]) => cmd === command).map(([, args]) => args);

beforeEach(async () => {
  localStorage.clear();
  clearCache();
  __resetHomeFeedForTests();
  backend = "en";
  invoke.mockImplementation(async (cmd: string, args) => {
    switch (cmd) {
      case "get_system_languages":
        return [];
      case "set_language":
        backend = args.language;
        return;
      case "get_home_page":
        return homePage();
      case "get_page_section":
        return explorePage();
      case "get_artist_view_all":
        return { title: PAGE_TITLES[backend], items: [mkTrack(9)] };
    }
  });
  setTestLanguages({
    de: {
      settings: { language: { title: "Sprache" } },
      menus: {
        tray: {
          show: "Anzeigen",
          playPause: "Wiedergabe / Pause",
          next: "Weiter",
          previous: "Zurück",
          quit: "Beenden",
        },
      },
      player: {
        equalizer: {
          unnamed: {
            myPreset: "Mein Preset",
            customCorrection: "Eigene Korrektur",
          },
        },
      },
    },
  });
  await applyLanguage("en");
  invoke.mockClear();
});
afterEach(async () => {
  cleanup();
  await i18n.changeLanguage("en");
});

function start(tvMode = false) {
  const store = signedIn(42);
  store.set(isAuthCheckingAtom, false);
  store.set(tvModeAtom, tvMode);
  render(
    <Provider store={store}>
      <App />
    </Provider>,
  );
  return store;
}

const played = (store: ReturnType<typeof start>) => ({
  track: store.get(currentTrackAtom),
  queue: store.get(queueAtom),
  source: store.get(playbackSourceAtom),
  playing: store.get(isPlayingAtom),
});

it("loads the open page again in the new language and leaves playback and settings alone", async () => {
  const store = start();
  await screen.findByText("Songs for you");
  await act(async () => {
    // Beside the title, which links to the album.
    fireEvent.click(screen.getByText("T2").closest("p")!);
  });
  const before = played(store);
  expect(before.track?.id).toBe(2);
  expect(before.queue.length).toBeGreaterThan(0);
  expect(before.playing).toBe(true);
  invoke.mockClear();

  const picker = screen.getByRole("button", { name: "System default" });
  fireEvent.click(picker);
  await act(async () => fireEvent.click(screen.getByText("Deutsch")));

  expect(await screen.findByText("Songs für dich")).toBeTruthy();
  expect(screen.queryByText("Songs for you")).toBeNull();
  expect(screen.getByText("Sprache")).toBeTruthy();
  expect(picker.isConnected).toBe(true);
  expect(played(store)).toEqual(before);
  expect(calls("get_home_page")).toHaveLength(1);
  expect([...new Set(invoke.mock.calls.map(([cmd]) => cmd))].sort()).toEqual([
    "eq_set_default_names",
    "get_home_page",
    "get_system_languages",
    "set_language",
    "set_tray_labels",
  ]);
});

const heading = () => screen.getByRole("heading", { level: 1 }).textContent;

it.each<[string, AppView]>([
  [
    "an Explore page",
    { type: "explorePage", apiPath: "pages/x", title: "New" },
  ],
  ["View all", { type: "viewAll", apiPath: "home/x", title: "New" }],
  [
    "an artist's View all",
    { type: "viewAll", apiPath: "artist/x", artistId: 5, title: "New" },
  ],
])(
  "heads %s in the new language, also when going back to it",
  async (_, view) => {
    const store = start();
    act(() => store.set(currentViewAtom, view));
    await screen.findAllByText(
      view.type === "explorePage" ? "New songs" : /^T\d/,
    );
    expect(heading()).toBe("New");

    fireEvent.click(screen.getByRole("button", { name: "System default" }));
    await act(async () => fireEvent.click(screen.getByText("Deutsch")));
    await vi.waitFor(() => expect(heading()).toBe("Alle neuen Titel"));

    act(() => store.set(currentViewAtom, { type: "home" }));
    await screen.findByText("Songs für dich");
    act(() => store.set(currentViewAtom, view));
    await vi.waitFor(() => expect(heading()).toBe("Alle neuen Titel"));
  },
);

it("labels the tray at startup and on every switch", async () => {
  start();
  expect(calls("set_tray_labels")).toEqual([
    {
      labels: {
        show: "Show",
        playPause: "Play / Pause",
        next: "Next Track",
        previous: "Previous Track",
        quit: "Quit",
      },
    },
  ]);
  fireEvent.click(screen.getByRole("button", { name: "System default" }));
  await act(async () => fireEvent.click(screen.getByText("Deutsch")));
  expect(calls("set_tray_labels")).toHaveLength(2);
  expect(calls("set_tray_labels")[1].labels).toMatchObject({
    show: "Anzeigen",
    quit: "Beenden",
  });
});

it("tells the equalizer what presets without a name are called", async () => {
  start();
  expect(calls("eq_set_default_names")).toEqual([
    {
      names: { myPreset: "My preset", customCorrection: "Custom correction" },
    },
  ]);
  fireEvent.click(screen.getByRole("button", { name: "System default" }));
  await act(async () => fireEvent.click(screen.getByText("Deutsch")));
  expect(calls("eq_set_default_names")).toHaveLength(2);
  expect(calls("eq_set_default_names")[1].names).toEqual({
    myPreset: "Mein Preset",
    customCorrection: "Eigene Korrektur",
  });
});

it("TV mode: stays in Settings with the focus it had, and Back shows Home in the new language", async () => {
  onTestFinished(stubLayout());
  start(true);
  await screen.findByText("Songs for you");
  fireEvent.click(screen.getByRole("button", { name: "Settings" }));
  const heading = await screen.findByRole("heading", { name: "Language" });
  const row = within(heading.closest("section")!).getByRole("button");
  act(() => row.focus());
  fireEvent.click(row);
  const choices = screen.getAllByRole("menuitem");
  expect(choices.map((choice) => choice.textContent)).toEqual([
    "System default",
    "English",
    "Deutsch",
  ]);
  await act(async () => fireEvent.click(choices[2]));

  expect(await screen.findByRole("heading", { name: "Sprache" })).toBe(heading);
  await screen.findByText("Songs für dich");
  await act(() => new Promise((resolve) => setTimeout(resolve, 50)));
  expect(document.activeElement).toBe(row);
  expect(heading.closest(".hidden")).toBeNull();

  pressKey(window, { key: "Escape" });
  expect(heading.isConnected).toBe(false);
  const title = screen.getByText("Songs für dich");
  expect(title.closest(".hidden")).toBeNull();
  expect(screen.queryByText("Songs for you")).toBeNull();
  await vi.waitFor(() =>
    expect(title.closest(".tv-screen")!.contains(document.activeElement)).toBe(
      true,
    ),
  );
});

it.each([
  ["Home", "Songs for you", "Songs für dich", 2, "T2"],
  ["Explore", "New songs", "Neue Titel", 8, "T8"],
])(
  "TV mode: a switch leaves a song from a row on %s playing",
  async (screenName, english, german, id, title) => {
    onTestFinished(stubLayout());
    const store = start(true);
    fireEvent.click(screen.getByRole("button", { name: screenName }));
    const row = (await screen.findByText(english)).closest("section")!;
    await act(async () => {
      fireEvent.click(within(row).getByText(title).closest("button")!);
    });
    const before = played(store);
    expect(before.track?.id).toBe(id);
    expect(before.queue.length).toBeGreaterThan(0);
    expect(before.playing).toBe(true);
    invoke.mockClear();

    fireEvent.click(screen.getByRole("button", { name: "Settings" }));
    fireEvent.click(
      await screen.findByRole("button", { name: /App language/ }),
    );
    await act(async () => fireEvent.click(screen.getByText("Deutsch")));
    expect(await screen.findByText(german)).toBeTruthy();
    expect(screen.queryByText(english)).toBeNull();
    expect(played(store)).toEqual(before);
    const sent = invoke.mock.calls.map(([cmd]) => cmd);
    expect(sent.filter((cmd) => /play|stop|pause|seek/.test(cmd))).toEqual([]);
  },
);
