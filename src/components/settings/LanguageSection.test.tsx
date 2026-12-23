import { afterEach, beforeEach, expect, it, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { Provider, createStore } from "jotai";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(async () => []) }));
vi.mock("@tauri-apps/api/event", () => ({ emit: vi.fn(async () => {}) }));

import { ToastProvider } from "../../contexts/ToastContext";
import i18n from "../../i18n";
import { setTestLanguages } from "../../i18n/testLanguages";
import LanguageSection from "./LanguageSection";

function show() {
  render(
    <Provider store={createStore()}>
      <ToastProvider>
        <LanguageSection />
      </ToastProvider>
    </Provider>,
  );
}
const buttons = () =>
  screen.queryAllByRole("button").map((button) => button.textContent);
const choose = async (from: string, to: string) => {
  fireEvent.click(screen.getByRole("button", { name: from }));
  const options = screen.getAllByRole("button", { name: to });
  await act(async () => fireEvent.click(options[options.length - 1]));
};

beforeEach(() => {
  localStorage.clear();
  setTestLanguages({
    de: {
      settings: {
        language: { title: "Sprache", systemDefault: "Systemsprache" },
      },
    },
    pl: { common: () => Promise.reject(new Error("no file")) },
  });
});
afterEach(async () => {
  cleanup();
  await i18n.changeLanguage("en");
});

it("lists System default, then the available languages by their own names", () => {
  show();
  expect(buttons()).toEqual(["System default"]);
  fireEvent.click(screen.getByRole("button"));
  expect(buttons()).toEqual([
    "System default",
    "System default",
    "English",
    "Deutsch",
    "Polski",
  ]);
});

it("is hidden while there is only one language", () => {
  setTestLanguages({});
  show();
  expect(screen.queryByText("Language")).toBeNull();
  expect(buttons()).toEqual([]);
});

it("changes the visible text and keeps focus on the picker", async () => {
  show();
  await choose("System default", "Deutsch");
  expect(await screen.findByText("Sprache")).toBeTruthy();
  expect(buttons()).toEqual(["Deutsch"]);
  expect(document.activeElement).toBe(screen.getByRole("button"));

  fireEvent.click(screen.getByRole("button"));
  expect(screen.getByText("Systemsprache")).toBeTruthy();
});

it("says so when a language can't be loaded, and keeps the choice", async () => {
  const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
  show();
  await choose("System default", "Polski");
  expect(await screen.findByText("Couldn't change the language")).toBeTruthy();
  expect(screen.getByRole("button", { name: "System default" })).toBeTruthy();
  expect(localStorage.getItem("sone.language.v1")).toBeNull();
  warn.mockRestore();
});
