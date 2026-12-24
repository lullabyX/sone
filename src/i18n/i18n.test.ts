import { afterEach, beforeEach, describe, expect, it } from "vitest";
import i18n, { AVAILABLE_LANGUAGES, loadLanguage } from ".";
import { LANGUAGES, matchLanguage, readLanguagePref } from "./languages";

const STORAGE_KEY = "sone.language.v1";
const all = LANGUAGES.map((l) => l.code);

describe("matchLanguage", () => {
  it("matches a regional locale to its base language", () => {
    expect(matchLanguage(["es_AR.UTF-8"], all)).toBe("es");
    expect(matchLanguage(["pt_PT"], all)).toBe("pt-BR");
  });

  it("matches exact codes with either separator and any case", () => {
    expect(matchLanguage(["pt-BR"], all)).toBe("pt-BR");
    expect(matchLanguage(["pt_br.utf8"], all)).toBe("pt-BR");
  });

  it("ignores languages that are not available", () => {
    expect(matchLanguage(["es_AR.UTF-8"], ["en"])).toBe("en");
  });

  it("takes the first candidate that matches", () => {
    expect(matchLanguage(["ja_JP", "de_AT"], all)).toBe("de");
    expect(matchLanguage(["en_GB", "de_AT"], all)).toBe("en");
  });

  it("falls back to English", () => {
    expect(matchLanguage(["sr_RS@latin", "C"], all)).toBe("en");
    expect(matchLanguage(["C.UTF-8", "POSIX", ""], all)).toBe("en");
    expect(matchLanguage([], all)).toBe("en");
  });

  it("does not match a language that only shares a prefix", () => {
    expect(matchLanguage(["est_EE"], all)).toBe("en");
  });
});

describe("readLanguagePref", () => {
  beforeEach(() => localStorage.removeItem(STORAGE_KEY));

  it("defaults to the system language", () => {
    expect(readLanguagePref()).toBe("system");
  });

  it("reads stored values", () => {
    localStorage.setItem(STORAGE_KEY, '"pt-BR"');
    expect(readLanguagePref()).toBe("pt-BR");
    localStorage.setItem(STORAGE_KEY, '"system"');
    expect(readLanguagePref()).toBe("system");
  });

  it("ignores unknown or broken values", () => {
    localStorage.setItem(STORAGE_KEY, '"xx"');
    expect(readLanguagePref()).toBe("system");
    localStorage.setItem(STORAGE_KEY, "not json");
    expect(readLanguagePref()).toBe("system");
    localStorage.setItem(STORAGE_KEY, "null");
    expect(readLanguagePref()).toBe("system");
  });
});

describe("loadLanguage", () => {
  afterEach(() => loadLanguage("en"));

  it("starts in English, which is always available", () => {
    expect(i18n.language).toBe("en");
    expect(AVAILABLE_LANGUAGES).toContain("en");
  });

  it.each(AVAILABLE_LANGUAGES)("switches the app to %s", async (code) => {
    document.documentElement.lang = "";
    await loadLanguage(code);
    expect(i18n.language).toBe(code);
    expect(document.documentElement.lang).toBe(code);
  });

  it.each(all.filter((code) => !AVAILABLE_LANGUAGES.includes(code)))(
    "stays in English when %s has no locale folder",
    async (code) => {
      await loadLanguage(code);
      expect(i18n.language).toBe("en");
      expect(document.documentElement.lang).toBe("en");
    },
  );
});

describe("translations", () => {
  afterEach(() => {
    i18n.removeResourceBundle("en", "test");
    i18n.removeResourceBundle("de", "test");
  });

  it("falls back to English and leaves names unescaped", () => {
    i18n.addResourceBundle("en", "test", { by: "by {{name}}", only: "Only" });
    i18n.addResourceBundle("de", "test", { by: "von {{name}}" });
    const t = i18n.getFixedT("de", "test" as "common") as unknown as (
      key: string,
      options?: object,
    ) => string;
    expect(t("by", { name: "Simon & Garfunkel" })).toBe(
      "von Simon & Garfunkel",
    );
    expect(t("only")).toBe("Only");
  });

  it("rejects unknown keys at compile time", () => {
    // @ts-expect-error the key is not in the English files
    expect(i18n.t("no.such.key")).toBe("no.such.key");
  });
});
