import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

import i18n from "../i18n";
import {
  clearCache,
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
    const page = { home: { sections: [] }, isStale: false };
    answer(page);
    expect(await pending).toBe(page);

    await getHomePage();
    expect(invoke).toHaveBeenCalledTimes(2);
    await i18n.changeLanguage("en");
    await getHomePage();
    expect(invoke).toHaveBeenCalledTimes(3);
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
