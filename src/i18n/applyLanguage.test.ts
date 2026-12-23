import { beforeEach, describe, expect, it, vi } from "vitest";
import type { LanguageCode } from "./languages";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock(".", async (importOriginal) => {
  const actual = await importOriginal<typeof import(".")>();
  const { LANGUAGES } = await import("./languages");
  return {
    ...actual,
    AVAILABLE_LANGUAGES: LANGUAGES.map((l) => l.code).filter((c) => c !== "sv"),
    loadLanguage: async (code: LanguageCode) => {
      if (code !== "sv") await actual.default.changeLanguage(code);
      return code !== "sv";
    },
  };
});

import i18n from ".";
import { formatNumber } from "../lib/localeFormat";
import { applyLanguage } from "./applyLanguage";

let systemLanguages: () => Promise<string[]>;
let setLanguage: () => Promise<void>;

const told = () =>
  invoke.mock.calls
    .filter(([cmd]) => cmd === "set_language")
    .map(([, args]) => args.language);

beforeEach(async () => {
  await i18n.changeLanguage("en");
  systemLanguages = async () => [];
  setLanguage = async () => {};
  invoke.mockReset();
  invoke.mockImplementation((cmd: string) =>
    cmd === "get_system_languages" ? systemLanguages() : setLanguage(),
  );
});

describe("applyLanguage", () => {
  it("resolves the system language and tells the backend its code", async () => {
    systemLanguages = async () => ["es_AR", "es", "es_AR.UTF-8"];
    expect(await applyLanguage("system")).toBe("es");
    expect(i18n.language).toBe("es");
    expect(told()).toEqual(["es"]);
  });

  it("uses a chosen language whatever the system's is", async () => {
    systemLanguages = async () => ["de_DE"];
    expect(await applyLanguage("pt-BR")).toBe("pt-BR");
    expect(told()).toEqual(["pt-BR"]);
  });

  it("keeps a chosen language when the system's can't be read", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    systemLanguages = async () => {
      throw new Error("no backend");
    };
    expect(await applyLanguage("de")).toBe("de");
    expect(told()).toEqual(["de"]);
    expect(formatNumber(1234567)).toBe("1.234.567");
    warn.mockRestore();
  });

  it("formats a chosen language the way the system's region does", async () => {
    systemLanguages = async () => ["es_AR", "es", "es_AR.UTF-8"];
    await applyLanguage("es");
    expect(formatNumber(1234)).toBe("1.234");
  });

  it("formats in the new language by the time the UI re-renders", async () => {
    let atChange = "";
    const onChange = () => (atChange = formatNumber(1234567));
    i18n.on("languageChanged", onChange);
    await applyLanguage("de");
    i18n.off("languageChanged", onChange);
    expect(atChange).toBe("1.234.567");
  });

  it("formats in the language actually shown", async () => {
    systemLanguages = async () => ["sv_SE"];
    await applyLanguage("sv");
    expect(formatNumber(1234567)).toBe("1,234,567");
  });

  it("writes numbers inside sentences the way the user's region does", async () => {
    systemLanguages = async () => ["en_IN"];
    await applyLanguage("system");
    expect(i18n.t("menus:selection.menuTitle", { count: 1234567 })).toBe(
      "12,34,567 songs",
    );
  });

  it("loads the language before telling the backend", async () => {
    let atInvoke = "";
    setLanguage = async () => {
      atInvoke = i18n.language;
    };
    await applyLanguage("pl");
    expect(atInvoke).toBe("pl");
  });

  it("tells the backend English when the language can't be shown", async () => {
    expect(await applyLanguage("sv")).toBe("en");
    expect(told()).toEqual(["en"]);
  });

  it("falls back to English when the system language can't be read", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    systemLanguages = async () => {
      throw new Error("no backend");
    };
    expect(await applyLanguage("system")).toBe("en");
    expect(told()).toEqual(["en"]);
    warn.mockRestore();
  });

  it("keeps the app's language when the backend can't be told", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    setLanguage = async () => {
      throw new Error("no backend");
    };
    expect(await applyLanguage("de")).toBe("de");
    expect(i18n.language).toBe("de");
    expect(warn).toHaveBeenCalled();
    warn.mockRestore();
  });

  it("doesn't let a slow system lookup undo a later choice", async () => {
    let answer!: (languages: string[]) => void;
    systemLanguages = () => new Promise((resolve) => (answer = resolve));
    const slow = applyLanguage("system");
    systemLanguages = async () => [];
    await applyLanguage("pl");
    answer(["de_DE"]);
    expect(await slow).toBe("pl");
    expect(i18n.language).toBe("pl");
    expect(told()).toEqual(["pl"]);
  });
});
