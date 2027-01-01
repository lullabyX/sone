import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { Provider } from "jotai";
import type { ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { userPlaylistsAtom } from "../atoms/playlists";
import { PageScrollProvider } from "../contexts/PageScrollContext";
import { ToastProvider } from "../contexts/ToastContext";
import { DISMISS_PRIORITY, registerDismissable } from "../lib/dismissStack";
import { useClosedByLayers } from "./equalizer/useClosedByLayers";
import { signedIn } from "./tv/tvTestUtils";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("react-easy-crop", () => ({ default: () => null }));

const api = vi.hoisted(() => ({
  getArtistPage: vi.fn(),
  getPlaylistDetails: vi.fn(),
  getPlaylistTracksPage: vi.fn(),
  getPlaylistRecommendations: vi.fn(),
}));
vi.mock("../api/tidal", async (original) => ({
  ...(await original<object>()),
  ...api,
}));

import { CreatePlaylistModal, EditPlaylistModal } from "./AddToPlaylistMenu";
import ArtistPage from "./ArtistPage";
import AvatarCropper from "./AvatarCropper";
import FolderContextMenu from "./FolderContextMenu";
import MediaContextMenu from "./MediaContextMenu";
import PlaylistView from "./PlaylistView";

class StubObserver {
  observe() {}
  disconnect() {}
  unobserve() {}
}

const editorClosed = vi.fn();
const editorEscaped = vi.fn();
const onClose = vi.fn();
const cursorPosition = { x: 10, y: 10 };
const playlist = { uuid: "p", title: "Mix" };

function Editor() {
  useClosedByLayers(editorClosed);
  return null;
}

let unregister: () => void;
beforeEach(() => {
  vi.stubGlobal("ResizeObserver", StubObserver);
  vi.stubGlobal("IntersectionObserver", StubObserver);
  for (const mock of [editorClosed, editorEscaped, onClose]) mock.mockClear();
  vi.mocked(invoke).mockResolvedValue(undefined);
  api.getArtistPage.mockResolvedValue({
    artistName: "Ann",
    bio: "Born in a small town.",
    topTracks: [],
    sections: [],
  });
  api.getPlaylistDetails.mockResolvedValue({
    ...playlist,
    description: "For rainy days. ".repeat(20),
  });
  api.getPlaylistRecommendations.mockResolvedValue({ items: [] });
  api.getPlaylistTracksPage.mockResolvedValue({
    items: [],
    totalNumberOfItems: 0,
    offset: 0,
    limit: 50,
  });
  unregister = registerDismissable(DISMISS_PRIORITY.equalizer, editorEscaped);
});
afterEach(() => {
  cleanup();
  unregister();
  vi.unstubAllGlobals();
});

async function show(ui: ReactNode) {
  const store = signedIn(42);
  store.set(userPlaylistsAtom, [playlist as never]);
  render(
    <Provider store={store}>
      <ToastProvider>
        <PageScrollProvider element={document.body}>
          <Editor />
          {ui}
        </PageScrollProvider>
      </ToastProvider>
    </Provider>,
  );
  await act(async () => {});
}
const click = (el: HTMLElement) => act(async () => void fireEvent.click(el));
const escape = () =>
  act(async () => void fireEvent.keyDown(window, { key: "Escape" }));

describe("a dialog over the equalizer", () => {
  it.each<[string, ReactNode, string, string]>([
    [
      "an artist's biography",
      <ArtistPage artistId={1} onBack={() => {}} />,
      "Read more",
      "Biography",
    ],
    [
      "a playlist's description",
      <PlaylistView playlistId="p" onBack={() => {}} />,
      "Read more",
      "Description",
    ],
    [
      "the question before a playlist is deleted",
      <MediaContextMenu
        item={{ type: "playlist", uuid: "p", title: "Mix" }}
        cursorPosition={cursorPosition}
        onClose={onClose}
      />,
      "Delete playlist",
      "Delete playlist?",
    ],
    [
      "the question before a folder is deleted",
      <FolderContextMenu
        folderId="f"
        folderName="Old"
        cursorPosition={cursorPosition}
        onClose={onClose}
      />,
      "Delete folder",
      "Delete folder?",
    ],
  ])("%s closes it, and goes with Escape", async (_, ui, opener, title) => {
    await show(ui);
    editorClosed.mockClear();
    await click(screen.getByText(opener));
    expect(screen.getByText(title)).toBeTruthy();
    expect(editorClosed).toHaveBeenCalledTimes(1);
    await escape();
    expect(screen.queryByText(title)).toBeNull();
    expect(screen.getByText(opener)).toBeTruthy();
    expect(editorEscaped).not.toHaveBeenCalled();
    expect(onClose).not.toHaveBeenCalled();
    await escape();
    expect([...editorEscaped.mock.calls, ...onClose.mock.calls].length).toBe(1);
  });

  it.each<[string, ReactNode]>([
    [
      "cropping a picture",
      <AvatarCropper imageSrc="x" onCancel={onClose} onConfirm={() => {}} />,
    ],
    [
      "creating a playlist",
      <CreatePlaylistModal
        trackIds={[]}
        onClose={onClose}
        onCreated={() => {}}
      />,
    ],
    [
      "editing a playlist",
      <EditPlaylistModal
        playlist={{ ...playlist }}
        onClose={onClose}
        onUpdated={() => {}}
      />,
    ],
  ])("%s does too", async (_, ui) => {
    await show(ui);
    expect(editorClosed).toHaveBeenCalled();
    await escape();
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(editorEscaped).not.toHaveBeenCalled();
  });

  it("renaming a folder does too", async () => {
    await show(
      <FolderContextMenu
        folderId="f"
        folderName="Old"
        cursorPosition={cursorPosition}
        onClose={onClose}
      />,
    );
    editorClosed.mockClear();
    await click(screen.getByText("Rename"));
    expect(editorClosed).toHaveBeenCalledTimes(1);
  });
});
