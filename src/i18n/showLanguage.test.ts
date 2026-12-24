import { beforeEach, describe, expect, it, vi } from "vitest";

const events = vi.hoisted(() => ({
  change: (_: { payload: string }) => {},
  registered: Promise.resolve() as Promise<unknown>,
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(async () => []) }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: (_: string, handler: typeof events.change) => {
    events.change = handler;
    return events.registered;
  },
}));

import i18n, { loadLanguage } from ".";
import { followLanguage } from "./showLanguage";
import { setTestLanguages } from "./testLanguages";

const settle = () => new Promise((resolve) => setTimeout(resolve));
function gate() {
  let open!: () => void;
  const passed = new Promise<void>((resolve) => (open = resolve));
  return { open, passed };
}

beforeEach(async () => {
  setTestLanguages({
    de: { common: { home: "Start" } },
    pl: { common: { home: "Główna" } },
  });
  events.registered = Promise.resolve();
  localStorage.setItem("sone.language.v1", '"de"');
  await loadLanguage("en");
});

describe("followLanguage", () => {
  it("shows the saved language", async () => {
    await followLanguage();
    expect(i18n.language).toBe("de");
  });

  it("keeps a language that arrived before the saved one was read", async () => {
    const registering = gate();
    events.registered = registering.passed;
    const following = followLanguage();
    events.change({ payload: "pl" });
    registering.open();
    await following;
    await settle();
    expect(i18n.language).toBe("pl");
  });

  it("ends on a language that arrives while the saved one's files load", async () => {
    const slow = gate();
    const common = () => slow.passed.then(() => ({ home: "Start" }));
    setTestLanguages({ de: { common }, pl: { common: { home: "Główna" } } });
    const following = followLanguage();
    await settle();
    events.change({ payload: "pl" });
    await vi.waitFor(() => expect(i18n.language).toBe("pl"));
    slow.open();
    await following;
    await settle();
    expect(i18n.language).toBe("pl");
    expect(document.documentElement.lang).toBe("pl");
  });
});
