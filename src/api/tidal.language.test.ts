import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

import i18n from "../i18n";
import {
  clearCache,
  clearPageCache,
  getAlbumPage,
  getArtistBio,
  getArtistPage,
  getArtistViewAll,
  getHomePage,
  getMixItems,
  getPageSection,
  invalidateCache,
  startPkceLoginWindow,
} from "./tidal";

beforeEach(async () => {
  clearCache();
  invoke.mockReset();
  invoke.mockImplementation(async () => ({ language: i18n.language }));
  await i18n.changeLanguage("en");
});
afterEach(() => i18n.changeLanguage("en"));

describe("page cache and language", () => {
  it.each([
    ["home", () => getHomePage()],
    ["section", () => getPageSection("pages/explore")],
    ["album", () => getAlbumPage(1)],
    ["artist", () => getArtistPage(1)],
    ["artist view all", () => getArtistViewAll(1, "artist/X/view-all")],
    ["mix", () => getMixItems("m")],
  ])("keeps one %s page per language", async (_name, load) => {
    await load();
    await load();
    expect(invoke).toHaveBeenCalledTimes(1);

    await i18n.changeLanguage("pl");
    await load();
    await load();
    expect(invoke).toHaveBeenCalledTimes(2);

    await i18n.changeLanguage("en");
    await load();
    expect(invoke).toHaveBeenCalledTimes(2);
  });

  it("shares results that don't depend on the language", async () => {
    await getArtistBio(1);
    await i18n.changeLanguage("pl");
    await getArtistBio(1);
    expect(invoke).toHaveBeenCalledTimes(1);
  });

  it("returns a home page pending across a switch but stores it nowhere", async () => {
    let answer!: (page: unknown) => void;
    invoke.mockImplementationOnce(
      () => new Promise((resolve) => (answer = resolve)),
    );
    const pending = getHomePage();
    await i18n.changeLanguage("pl");
    clearPageCache();
    const page = { home: { sections: [] }, isStale: false };
    answer(page);
    expect(await pending).toBe(page);

    await getHomePage();
    expect(invoke).toHaveBeenCalledTimes(2);
    await i18n.changeLanguage("en");
    clearPageCache();
    await getHomePage();
    expect(invoke).toHaveBeenCalledTimes(3);
  });

  it("doesn't keep a page pending across a switch there and back", async () => {
    let answer!: (page: unknown) => void;
    invoke.mockImplementationOnce(
      () => new Promise((resolve) => (answer = resolve)),
    );
    const pending = getHomePage();
    for (const language of ["pl", "en"]) {
      await i18n.changeLanguage(language);
      clearPageCache();
    }
    answer({ home: { sections: [] }, isStale: false });
    await pending;
    await getHomePage();
    expect(invoke).toHaveBeenCalledTimes(2);
  });

  it("drops only pages when they are cleared", async () => {
    await getHomePage();
    await getMixItems("m");
    await getArtistBio(1);
    clearPageCache();
    await getArtistBio(1);
    expect(invoke).toHaveBeenCalledTimes(3);
    await getHomePage();
    await getMixItems("m");
    expect(invoke).toHaveBeenCalledTimes(5);
  });

  it("still drops a refreshed mix by its id, in every language", async () => {
    await getMixItems("a");
    await getMixItems("b");
    await i18n.changeLanguage("pl");
    await getMixItems("a");
    expect(invoke).toHaveBeenCalledTimes(3);

    invalidateCache("mix-page:a");
    await getMixItems("a");
    await i18n.changeLanguage("en");
    await getMixItems("a");
    expect(invoke).toHaveBeenCalledTimes(5);
    await getMixItems("b");
    expect(invoke).toHaveBeenCalledTimes(5);
  });
});

it("titles the sign-in window in the app language", async () => {
  await startPkceLoginWindow();
  expect(invoke).toHaveBeenLastCalledWith("start_pkce_login_window", {
    title: "Sign in to TIDAL",
    zoom: null,
  });
  i18n.addResourceBundle("de", "auth", { loginWindowTitle: "Anmelden" });
  await i18n.changeLanguage("de");
  await startPkceLoginWindow(2);
  expect(invoke).toHaveBeenLastCalledWith("start_pkce_login_window", {
    title: "Anmelden",
    zoom: 2,
  });
  i18n.removeResourceBundle("de", "auth");
});

describe("artist page track sections", () => {
  const items = [{ id: 1 }];

  it("marks an untitled v1 list as the popular tracks", async () => {
    invoke.mockResolvedValue({
      rows: [
        { modules: [{ type: "TRACK_LIST", pagedList: { items } }] },
        {
          modules: [
            { type: "TRACK_LIST", title: "Hits", pagedList: { items } },
          ],
        },
      ],
    });
    const { sections } = await getArtistPage(2);
    expect(sections.map((s) => [s.title, !!s.isPopularTracks])).toEqual([
      ["", true],
      ["Hits", false],
    ]);
  });

  it("leaves an untitled v2 list untitled", async () => {
    invoke.mockResolvedValue({
      item: { data: { name: "X" } },
      items: [{ items: [{ type: "TRACK", data: { id: 1 } }] }],
    });
    const { sections } = await getArtistPage(3);
    expect(sections).toHaveLength(1);
    expect(sections[0].title).toBe("");
    expect(sections[0].isPopularTracks).toBeFalsy();
  });
});
