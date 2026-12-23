import { afterEach, beforeEach, expect, it, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { Provider } from "jotai";
import { useRef } from "react";
import { allPlaylistsAtom } from "../atoms/playlists";
import { ToastProvider } from "../contexts/ToastContext";
import type { Playlist } from "../types";
import { signedIn } from "./tv/tvTestUtils";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => Promise.resolve(undefined)),
}));
const addTracks = vi.hoisted(() => vi.fn());
vi.mock("../hooks/usePlaylists", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../hooks/usePlaylists")>()),
  usePlaylists: () => ({ addTracksToPlaylist: addTracks }),
}));

import AddToPlaylistMenu from "./AddToPlaylistMenu";

function Menu({ trackIds }: { trackIds: number[] }) {
  const anchor = useRef<HTMLButtonElement>(null);
  return (
    <AddToPlaylistMenu
      trackIds={trackIds}
      anchorRef={anchor}
      onClose={vi.fn()}
    />
  );
}

async function addTo(title: string, trackIds: number[], added: number[]) {
  addTracks.mockResolvedValueOnce(added);
  const store = signedIn(42);
  store.set(allPlaylistsAtom, [{ uuid: "p", title } as Playlist]);
  render(
    <Provider store={store}>
      <ToastProvider>
        <Menu trackIds={trackIds} />
      </ToastProvider>
    </Provider>,
  );
  await act(async () => {
    fireEvent.click(screen.getByText(title));
  });
}

beforeEach(() => localStorage.clear());
afterEach(cleanup);

it("says what was added", async () => {
  await addTo("Road trip", [1], [1]);
  expect(screen.getByText('Added to "Road trip"')).toBeTruthy();
  cleanup();
  await addTo("Road trip", [1, 2], [1, 2]);
  expect(screen.getByText('Added 2 tracks to "Road trip"')).toBeTruthy();
});

it("counts the tracks already there and adds them on request", async () => {
  await addTo('The "best"', [1, 2, 3], [1]);
  expect(
    screen.getByText('Added 1 track to "The "best"" · 2 already there'),
  ).toBeTruthy();

  addTracks.mockResolvedValueOnce([2, 3]);
  await act(async () => {
    fireEvent.click(screen.getByRole("button", { name: "Add them too" }));
  });
  expect(addTracks).toHaveBeenLastCalledWith("p", [2, 3], "ADD");
  expect(screen.getByText('Added 2 tracks again to "The "best""')).toBeTruthy();
});

it("offers to add a track that is already there again", async () => {
  await addTo("Road trip", [1], []);
  expect(screen.getByText('Already in "Road trip"')).toBeTruthy();

  addTracks.mockRejectedValueOnce(new Error("offline"));
  await act(async () => {
    fireEvent.click(screen.getByRole("button", { name: "Add anyway" }));
  });
  expect(screen.getByText("Failed to add track")).toBeTruthy();
});
