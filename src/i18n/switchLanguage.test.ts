import { beforeEach, describe, expect, it, vi } from "vitest";
import { createStore } from "jotai";

const invoke = vi.hoisted(() => vi.fn());
const emit = vi.hoisted(() => vi.fn(async () => {}));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/api/event", () => ({ emit }));
const resetHomeFeed = vi.hoisted(() => vi.fn());
vi.mock("../hooks/useHomeFeed", () => ({ resetHomeFeed }));

import i18n from ".";
import { clearPageCache, getHomePage } from "../api/tidal";
import { languagePrefAtom, pagesVersionAtom } from "../atoms/language";
import { formatNumber } from "../lib/localeFormat";
import { applyLanguage, startLanguage, switchLanguage } from "./applyLanguage";
import { setTestLanguages } from "./testLanguages";

function gate() {
  let open!: () => void;
  const passed = new Promise<void>((resolve) => (open = resolve));
  return { open, passed };
}
const settle = () => new Promise((resolve) => setTimeout(resolve));

let store: ReturnType<typeof createStore>;
let system: string[];
let setLanguage: (language: string) => Promise<void>;
let backend: string;

const de = { common: { home: "Start" } };
const pl = { common: { home: "Główna" } };
const es = {
  common: async () => {
    throw new Error("no file");
  },
};
const slowGerman = () => {
  const slow = gate();
  const common = () => slow.passed.then(() => de.common);
  setTestLanguages({ de: { common }, pl, es });
  return slow;
};
const saved = () => localStorage.getItem("sone.language.v1");
const told = () =>
  invoke.mock.calls
    .filter(([cmd]) => cmd === "set_language")
    .map(([, args]) => args.language);
const pagesAsked = () =>
  invoke.mock.calls.filter(([cmd]) => cmd === "get_home_page").length;
const version = () => store.get(pagesVersionAtom);

beforeEach(async () => {
  localStorage.clear();
  system = [];
  setLanguage = async () => {};
  backend = "en";
  invoke.mockImplementation(async (cmd: string, args) => {
    if (cmd === "get_system_languages") return system;
    if (cmd === "get_home_page") return { language: backend };
    await setLanguage(args.language);
    backend = args.language;
  });
  setTestLanguages({ de, pl, es });
  await applyLanguage("en");
  clearPageCache();
  store = createStore();
  store.set(languagePrefAtom, "en");
  vi.clearAllMocks();
});

describe("switchLanguage", () => {
  it("shows the text, tells the backend, forgets the pages, then loads them again", async () => {
    const seen: string[] = [];
    const note = (step: string) => () => void seen.push(step);
    const onText = note("text");
    i18n.on("languageChanged", onText);
    setLanguage = async () => {
      seen.push("telling");
      await settle();
      seen.push("told");
    };
    resetHomeFeed.mockImplementationOnce(note("feed forgotten"));
    store.sub(pagesVersionAtom, note("pages"));

    expect(await switchLanguage(store, "de")).toBe(true);
    i18n.off("languageChanged", onText);
    expect(seen).toEqual([
      "text",
      "telling",
      "told",
      "feed forgotten",
      "pages",
    ]);
    expect(i18n.t("common:home")).toBe("Start");
    expect(saved()).toBe('"de"');
    expect(emit).toHaveBeenCalledExactlyOnceWith("language-changed", "de");
  });

  it("keeps no page requested before the backend switched", async () => {
    const telling = gate();
    setLanguage = () => telling.passed;
    const switching = switchLanguage(store, "de");
    await vi.waitFor(() => expect(told()).toEqual(["de"]));
    expect(await getHomePage()).toEqual({ language: "en" });
    telling.open();
    await switching;
    expect(await getHomePage()).toEqual({ language: "de" });
    expect(pagesAsked()).toBe(2);
  });

  it("ends on the last of two choices when the first one's files are slower", async () => {
    const slow = slowGerman();
    const first = switchLanguage(store, "de");
    await settle();
    await switchLanguage(store, "pl");
    slow.open();
    expect(await first).toBe(true);
    await settle();

    expect(i18n.language).toBe("pl");
    expect(document.documentElement.lang).toBe("pl");
    expect(saved()).toBe('"pl"');
    expect(told()).toEqual(["pl"]);
    expect(emit.mock.calls).toEqual([["language-changed", "pl"]]);
    expect(version()).toBe(1);
  });

  it("drops a slow choice when the language already shown is chosen again", async () => {
    const slow = slowGerman();
    const first = switchLanguage(store, "de");
    await settle();
    await switchLanguage(store, "en");
    slow.open();
    await first;
    expect(i18n.language).toBe("en");
    expect(saved()).toBe('"en"');
    expect(told()).toEqual([]);
    expect(version()).toBe(0);
  });

  it("tells the backend the last choice last, and loads the pages once", async () => {
    const telling = gate();
    setLanguage = (language) =>
      language === "de" ? telling.passed : Promise.resolve();
    const first = switchLanguage(store, "de");
    await vi.waitFor(() => expect(told()).toEqual(["de"]));
    const second = switchLanguage(store, "en");
    await settle();
    expect(told()).toEqual(["de"]);
    telling.open();
    await Promise.all([first, second]);
    expect(told()).toEqual(["de", "en"]);
    expect(backend).toBe("en");
    expect(saved()).toBe('"en"');
    expect(version()).toBe(1);
  });

  it("still loads the pages when the same language is chosen twice", async () => {
    const telling = gate();
    setLanguage = () => telling.passed;
    const first = switchLanguage(store, "de");
    await vi.waitFor(() => expect(told()).toEqual(["de"]));
    const second = switchLanguage(store, "de");
    telling.open();
    await Promise.all([first, second]);
    expect(version()).toBe(1);
  });

  it("changes nothing when the language can't be loaded", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    await switchLanguage(store, "de");
    vi.clearAllMocks();
    expect(await switchLanguage(store, "es")).toBe(false);
    expect(i18n.language).toBe("de");
    expect(document.documentElement.lang).toBe("de");
    expect(saved()).toBe('"de"');
    expect(told()).toEqual([]);
    expect(emit).not.toHaveBeenCalled();
    expect(version()).toBe(1);
    warn.mockRestore();
  });

  it("finishes the switch before one that can't be loaded", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    const telling = gate();
    setLanguage = () => telling.passed;
    const first = switchLanguage(store, "de");
    await vi.waitFor(() => expect(told()).toEqual(["de"]));
    const second = switchLanguage(store, "es");
    await settle();
    telling.open();
    expect(await first).toBe(true);
    expect(await second).toBe(false);
    expect(i18n.language).toBe("de");
    expect(saved()).toBe('"de"');
    expect(backend).toBe("de");
    expect(version()).toBe(1);
    warn.mockRestore();
  });

  it("only saves the choice when the system's language is already shown", async () => {
    system = ["de_DE.UTF-8"];
    await switchLanguage(store, "de");
    vi.clearAllMocks();
    const onText = vi.fn();
    i18n.on("languageChanged", onText);
    expect(await switchLanguage(store, "system")).toBe(true);
    i18n.off("languageChanged", onText);
    expect(saved()).toBe('"system"');
    expect(onText).not.toHaveBeenCalled();
    expect(told()).toEqual([]);
    expect(resetHomeFeed).not.toHaveBeenCalled();
    expect(version()).toBe(1);
  });

  it("uses the system region's formats while its language is chosen", async () => {
    system = ["de_AT.UTF-8"];
    await switchLanguage(store, "pl");
    expect(formatNumber(1234567)).toBe((1234567).toLocaleString("pl"));
    await switchLanguage(store, "de");
    expect(formatNumber(1234567)).toBe((1234567).toLocaleString("de-AT"));
    expect(formatNumber(1234567)).not.toBe((1234567).toLocaleString("de"));
  });
});

describe("startLanguage", () => {
  it("loads no page again when the app draws after the language is known", async () => {
    await startLanguage(store, "de", () => false);
    expect(backend).toBe("de");
    expect(resetHomeFeed).not.toHaveBeenCalled();
    expect(version()).toBe(0);
  });

  it("loads the pages again when the app was drawn before", async () => {
    const telling = gate();
    setLanguage = () => telling.passed;
    let drawn = false;
    const starting = startLanguage(store, "de", () => drawn);
    await vi.waitFor(() => expect(told()).toEqual(["de"]));
    drawn = true;
    expect(await getHomePage()).toEqual({ language: "en" });
    telling.open();
    await starting;
    expect(resetHomeFeed).toHaveBeenCalledOnce();
    expect(version()).toBe(1);
    expect(await getHomePage()).toEqual({ language: "de" });
  });

  it("loads no page again when the language is English, as pages were", async () => {
    await startLanguage(store, "en", () => true);
    expect(told()).toEqual(["en"]);
    expect(resetHomeFeed).not.toHaveBeenCalled();
    expect(version()).toBe(0);
  });

  it("shows only the area whose file is broken in English", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    setTestLanguages({ de: { ...de, browse: es.common } });
    await startLanguage(store, "de", () => false);
    expect(i18n.language).toBe("de");
    expect(i18n.t("common:home")).toBe("Start");
    expect(i18n.t("browse:library.title")).toBe("Your Library");
    expect(warn).toHaveBeenCalledOnce();
    warn.mockRestore();
  });

  it.each([
    ["chosen again", async () => {}],
    ["chosen after another", () => switchLanguage(store, "en")],
  ])("tries a broken file again when the language is %s", async (_, before) => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    const file = vi
      .fn(
        async (): Promise<Record<string, unknown>> => ({
          library: { title: "Bibliothek" },
        }),
      )
      .mockRejectedValueOnce(new Error("no file"));
    setTestLanguages({ de: { ...de, browse: file } });
    await startLanguage(store, "de", () => false);
    expect(i18n.t("browse:library.title")).toBe("Your Library");

    const onText = vi.fn();
    await before();
    i18n.on("languageChanged", onText);
    expect(await switchLanguage(store, "de")).toBe(true);
    expect(i18n.t("browse:library.title")).toBe("Bibliothek");
    expect(onText).toHaveBeenCalledOnce();

    await switchLanguage(store, "de");
    i18n.off("languageChanged", onText);
    expect(file).toHaveBeenCalledTimes(2);
    i18n.removeResourceBundle("de", "browse");
    warn.mockRestore();
  });

  it("leaves the pages to a choice made meanwhile", async () => {
    const slow = slowGerman();
    const starting = startLanguage(store, "de", () => true);
    await settle();
    await switchLanguage(store, "pl");
    slow.open();
    await starting;
    expect(i18n.language).toBe("pl");
    expect(told()).toEqual(["pl"]);
    expect(version()).toBe(1);
  });
});

it("a language that can't be loaded at startup shows English in the region's formats", async () => {
  const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
  system = ["en_IN"];
  expect(await applyLanguage("es")).toBe("en");
  expect(formatNumber(1234567)).toBe("12,34,567");
  expect(told()).toEqual(["en"]);
  warn.mockRestore();
});
