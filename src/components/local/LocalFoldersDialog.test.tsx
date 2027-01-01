import { afterEach, beforeEach, expect, it, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { Provider, createStore } from "jotai";
import { ToastProvider } from "../../contexts/ToastContext";
import { localLibraryAtom } from "../../atoms/local";
import { localFolder, localLibrary } from "../../lib/localLibrary.fixture";
import { deferred } from "../tv/tvTestUtils";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

import LocalFoldersDialog from "./LocalFoldersDialog";

const usb = localFolder({ id: 7, path: "/run/media/usb", connected: false });

function setup() {
  const store = createStore();
  store.set(localLibraryAtom, localLibrary({ folders: [localFolder(), usb] }));
  const onClose = vi.fn();
  const opener = document.body.appendChild(document.createElement("button"));
  opener.focus();
  const view = render(
    <Provider store={store}>
      <ToastProvider>
        <LocalFoldersDialog onClose={onClose} />
      </ToastProvider>
    </Provider>,
  );
  return { ...view, onClose, opener };
}

const button = (name: string) => screen.getByRole("button", { name });
const click = (name: string) =>
  act(async () => {
    fireEvent.click(button(name));
  });
const tab = (shiftKey = false) =>
  fireEvent.keyDown(document.activeElement!, { key: "Tab", shiftKey });
const calls = (cmd: string) => invoke.mock.calls.filter(([c]) => c === cmd);

beforeEach(() => {
  invoke.mockReset();
  invoke.mockResolvedValue(undefined);
});
afterEach(() => {
  cleanup();
  document.body.innerHTML = "";
});

it("lists each folder with its songs or as not connected", () => {
  setup();
  expect(screen.getByRole("dialog", { name: "Local folders" })).toBeTruthy();
  expect(screen.getByTitle("/home/me/Music")).toBeTruthy();
  expect(screen.getByText("2 songs")).toBeTruthy();
  expect(
    screen.getByText("Not connected. Its songs come back when the drive does."),
  ).toBeTruthy();
  expect(
    screen.getByText("Removing a folder never deletes files."),
  ).toBeTruthy();
});

it("cuts a long path before its last folder, which tells folders apart", () => {
  setup();
  const parts = [
    ...screen.getByTitle("/home/me/Music").querySelectorAll("span"),
  ];
  expect(parts.map((part) => part.textContent)).toEqual(["/home/me", "/Music"]);
  expect(parts[0].className).toContain("truncate");
  expect(parts[1].className).toContain("shrink-0");
});

it("removes a folder and stays open", async () => {
  const { onClose } = setup();
  await click("Remove /run/media/usb");
  expect(calls("remove_local_folder")).toEqual([
    ["remove_local_folder", { folderId: 7 }],
  ]);
  expect(onClose).not.toHaveBeenCalled();
});

it("says so when a folder can't be removed", async () => {
  setup();
  invoke.mockRejectedValue({ kind: "Io", message: "/home/me" });
  await click("Remove /home/me/Music");
  expect(screen.getByText("Couldn't remove the folder")).toBeTruthy();
});

it("opens one picker at a time and says nothing about a cancel", async () => {
  setup();
  const picker = deferred<boolean>();
  invoke.mockReturnValue(picker.promise);
  await click("Add folder");
  await click("Add folder");
  expect(calls("pick_local_folder")).toEqual([
    [
      "pick_local_folder",
      { labels: { title: "Add folder", accept: "Add", cancel: "Cancel" } },
    ],
  ]);

  await act(async () => picker.resolve(false));
  expect(document.querySelector(".sone-toasts")).toBeNull();
  await click("Add folder");
  expect(calls("pick_local_folder")).toHaveLength(2);
});

it("says so when a folder can't be added, and can try again", async () => {
  setup();
  invoke.mockRejectedValue({ kind: "Io", message: "/home/me" });
  await click("Add folder");
  expect(screen.getByText("Couldn't add the folder")).toBeTruthy();
  await click("Add folder");
  expect(calls("pick_local_folder")).toHaveLength(2);
});

it("closes on Escape, its button and a click beside it, not inside it", () => {
  const { onClose } = setup();
  const dialog = screen.getByRole("dialog");
  fireEvent.click(dialog);
  expect(onClose).not.toHaveBeenCalled();
  fireEvent.click(dialog.parentElement!);
  fireEvent.click(button("Close"));
  fireEvent.keyDown(window, { key: "Escape" });
  expect(onClose).toHaveBeenCalledTimes(3);
});

it("keeps Tab inside and gives the focus back", () => {
  const { opener, unmount } = setup();
  expect(document.activeElement).toBe(screen.getByRole("dialog"));
  tab(true);
  expect(document.activeElement).toBe(button("Add folder"));
  tab();
  expect(document.activeElement).toBe(button("Close"));
  tab(true);
  expect(document.activeElement).toBe(button("Add folder"));

  // As after removing a folder, whose button had the focus.
  button("Add folder").blur();
  fireEvent.keyDown(document.body, { key: "Tab" });
  expect(document.activeElement).toBe(button("Close"));

  unmount();
  expect(document.activeElement).toBe(opener);
});
