import { afterEach, beforeEach, expect, it, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { Provider, createStore } from "jotai";
import { localDeletionAtom, localLibraryAtom } from "../../atoms/local";
import { currentTrackAtom } from "../../atoms/playback";
import { tvModeAtom } from "../../atoms/tv";
import { ToastProvider } from "../../contexts/ToastContext";
import { loadLanguage } from "../../i18n";
import {
  localFolder,
  localLibrary,
  localSong,
} from "../../lib/localLibrary.fixture";
import type { LocalLibrary } from "../../types";
import { deferred } from "../tv/tvTestUtils";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

import SettingsSheet from "./SettingsSheet";

const FAILED = "Couldn't delete all local music data";
const DELETED = "Local music data deleted";
const EMPTY = localLibrary({ folders: [], songs: [], albums: [] });

let deletion: () => Promise<void>;

function setup(library: LocalLibrary | null = localLibrary()) {
  const store = createStore();
  store.set(localLibraryAtom, library);
  const onClose = vi.fn();
  const sheet = (open: boolean) => (
    <Provider store={store}>
      <ToastProvider>
        <SettingsSheet open={open} onClose={onClose} initialTab="utilities" />
      </ToastProvider>
    </Provider>
  );
  const { rerender } = render(sheet(true));
  return {
    store,
    onClose,
    closeSettings: () => rerender(sheet(false)),
    openSettings: () => rerender(sheet(true)),
  };
}

const button = (name: string) =>
  screen.getByRole<HTMLButtonElement>("button", { name });
const opener = () => button("Delete…");
const dialog = () => screen.queryByRole("dialog");
const field = () =>
  screen.getByRole<HTMLInputElement>("textbox", {
    name: "Type delete to confirm",
  });
const type = (value: string) =>
  fireEvent.change(field(), { target: { value } });
const open = () => fireEvent.click(opener());
const submit = () =>
  act(async () => {
    fireEvent.submit(field().form!);
  });
const deletions = () =>
  invoke.mock.calls.filter(([cmd]) => cmd === "delete_local_data").length;

beforeEach(() => {
  deletion = () => Promise.resolve();
  invoke.mockReset();
  invoke.mockImplementation((cmd: string) =>
    cmd === "delete_local_data" ? deletion() : Promise.resolve(undefined),
  );
  vi.spyOn(console, "error").mockImplementation(() => {});
});
afterEach(async () => {
  cleanup();
  vi.restoreAllMocks();
  localStorage.clear();
  sessionStorage.clear();
  await loadLanguage("en");
});

it.each([
  ["before the library has loaded", null, true],
  ["with nothing stored", EMPTY, true],
  ["with a folder", { ...EMPTY, folders: [localFolder()] }, false],
  ["with songs", { ...EMPTY, songs: [localSong(1)] }, false],
])("the row %s", (_when, library, disabled) => {
  setup(library);
  expect(screen.getByText("Local music data")).toBeTruthy();
  expect(opener().disabled).toBe(disabled);
});

it("isn't there in TV mode", () => {
  const { store } = setup();
  act(() => store.set(tvModeAtom, true));
  expect(screen.getByText("Refresh App")).toBeTruthy();
  expect(screen.queryByText("Local music data")).toBeNull();
});

it.each([
  [1, "SONE forgets 1 folder. This can't be undone."],
  [3, "SONE forgets 3 folders. This can't be undone."],
  [
    0,
    "SONE forgets everything it knows about your local music. This can't be undone.",
  ],
])("says what is lost with %i folders", (count, text) => {
  const folders = Array.from({ length: count }, (_, id) => localFolder({ id }));
  setup(localLibrary({ folders }));
  open();
  expect(
    screen.getByRole("dialog", { name: "Delete all local music data?" }),
  ).toBeTruthy();
  expect(screen.getByText(text)).toBeTruthy();
  expect(screen.getByText("Your music files stay on disk.")).toBeTruthy();
});

it.each([
  ["", false],
  ["delet", false],
  ["delete it", false],
  ["delete", true],
  ["DELETE", true],
  [" Delete ", true],
])("typing %j allows it: %s", async (text, allowed) => {
  setup();
  open();
  type(text);
  expect(button("Delete").disabled).toBe(!allowed);
  await submit();
  expect(deletions()).toBe(allowed ? 1 : 0);
});

it.each([
  ["delete", false],
  ["lösche", false],
  ["löschen", true],
  [" LÖSCHEN ", true],
  ["loschen", true],
  ["lo\u0308schen", true],
])("in German, typing %j allows it: %s", async (text, allowed) => {
  await loadLanguage("de");
  setup();
  fireEvent.click(button("Löschen\u00a0…"));
  const word = screen.getByRole<HTMLInputElement>("textbox", {
    name: "Gib zur Bestätigung löschen ein",
  });
  fireEvent.change(word, { target: { value: text } });
  expect(button("Löschen").disabled).toBe(!allowed);
  await act(async () => {
    fireEvent.submit(word.form!);
  });
  expect(deletions()).toBe(allowed ? 1 : 0);
});

it.each([
  ["Escape", () => fireEvent.keyDown(field(), { key: "Escape" })],
  ["Cancel", () => fireEvent.click(button("Cancel"))],
  ["a click outside", () => fireEvent.click(dialog()!.parentElement!)],
])("%s closes only the dialog, and it reopens empty", (_how, close) => {
  const { onClose } = setup();
  opener().focus();
  open();
  expect(document.activeElement).toBe(field());
  type("delete");
  close();
  expect(dialog()).toBeNull();
  expect(onClose).not.toHaveBeenCalled();
  expect(document.activeElement).toBe(opener());
  open();
  expect(field().value).toBe("");
});

it("deletes, says so and gives the focus back to the row", async () => {
  const { store } = setup();
  store.set(currentTrackAtom, localSong(1));
  open();
  type("delete");
  await submit();
  expect(dialog()).toBeNull();
  expect(screen.getByText(DELETED)).toBeTruthy();
  expect(store.get(currentTrackAtom)).toBeNull();
  // The button is about to be greyed out.
  expect(
    document.activeElement?.contains(screen.getByText("Local music data")),
  ).toBe(true);
  expect(document.activeElement).not.toBe(document.body);
  act(() => store.set(localLibraryAtom, EMPTY));
  expect(opener().disabled).toBe(true);
});

it("can't be closed or sent twice while it deletes", async () => {
  const { onClose } = setup();
  const running = deferred();
  deletion = () => running.promise;
  open();
  type("delete");
  await act(async () => {
    fireEvent.submit(field().form!);
    fireEvent.submit(field().form!);
  });
  expect(button("Deleting…").disabled).toBe(true);
  expect(button("Cancel").disabled).toBe(true);
  expect(field().readOnly).toBe(true);
  await submit();
  fireEvent.keyDown(field(), { key: "Escape" });
  fireEvent.click(dialog()!.parentElement!);
  expect(dialog()).toBeTruthy();
  expect(onClose).not.toHaveBeenCalled();
  expect(deletions()).toBe(1);
  await act(async () => running.resolve());
  expect(dialog()).toBeNull();
});

it("stays open with the error, and can be tried again", async () => {
  const { store } = setup();
  deletion = () => Promise.reject("busy");
  open();
  type("delete");
  button("Delete").focus();
  await submit();
  expect(screen.getByRole("alert").textContent).toBe(FAILED);
  expect(document.activeElement).toBe(field());
  // The library is empty by now, though files are left.
  act(() => store.set(localLibraryAtom, EMPTY));
  expect(screen.getByText(/SONE forgets 1 folder\./)).toBeTruthy();

  fireEvent.click(button("Cancel"));
  expect(opener().disabled).toBe(false);
  open();
  expect(screen.queryByRole("alert")).toBeNull();
  deletion = () => Promise.resolve();
  type("delete");
  await submit();
  expect(screen.getByText(DELETED)).toBeTruthy();
  expect(opener().disabled).toBe(true);
});

it.each([
  [true, DELETED],
  [false, FAILED],
])(
  "finishes after the settings were closed (works: %s)",
  async (works, text) => {
    const { store, closeSettings, openSettings } = setup();
    const running = deferred();
    deletion = () => running.promise;
    open();
    type("delete");
    await submit();
    closeSettings();
    openSettings();
    fireEvent.click(button("Utilities"));
    expect(dialog()).toBeNull();
    expect(opener().disabled).toBe(true);
    closeSettings();
    await act(async () => (works ? running.resolve() : running.reject("busy")));
    expect(screen.getByText(text)).toBeTruthy();
    expect(store.get(localDeletionAtom)).toBe(works ? null : "failed");
  },
);
