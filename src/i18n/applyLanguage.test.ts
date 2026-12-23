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
      await actual.default.changeLanguage(code === "sv" ? "en" : code);
    },
  };
});

import i18n from ".";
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

  it("uses a chosen language without asking for the system's", async () => {
    expect(await applyLanguage("pt-BR")).toBe("pt-BR");
    expect(invoke.mock.calls).toEqual([
      ["set_language", { language: "pt-BR" }],
    ]);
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
    await applyLanguage("pl");
    answer(["de_DE"]);
    expect(await slow).toBe("pl");
    expect(i18n.language).toBe("pl");
    expect(told()).toEqual(["pl"]);
  });
});
