import { afterEach, beforeEach, expect, it, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { Provider } from "jotai";
import { ToastProvider } from "../contexts/ToastContext";
import i18n from "../i18n";
import "../i18n/showLanguage";
import { mkTrack, signedIn } from "./tv/tvTestUtils";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => Promise.resolve(undefined)),
}));
const nav = vi.hoisted(() => ({
  navigateToAlbum: vi.fn(),
  navigateToArtist: vi.fn(),
  navigateToMix: vi.fn(),
}));
vi.mock("../hooks/useNavigation", () => ({ useNavigation: () => nav }));

import TrackList from "./TrackList";

const tracks = [
  mkTrack(1, {
    title: "Song",
    artist: { id: 7, name: "Band" },
    mixes: { TRACK_MIX: "mix-1" },
    dateAdded: new Date().toISOString(),
  }),
  mkTrack(2, { title: "Old", dateAdded: "2020-05-14T12:00:00Z" }),
];

function showList() {
  const { container } = render(
    <Provider store={signedIn(42)}>
      <ToastProvider>
        <TrackList tracks={tracks} onPlay={vi.fn()} showDateAdded />
      </ToastProvider>
    </Provider>,
  );
  return container.querySelector("[data-row-key]") as HTMLElement;
}

beforeEach(() => {
  localStorage.clear();
  i18n.addResourceBundle("de", "menus", {
    trackList: { title: "Titel", thisWeek: "Diese Woche" },
    track: { goToRadio: "Zum Titelradio" },
  });
  i18n.addResourceBundle("de", "common", { moreOptions: "Weitere Optionen" });
});
afterEach(async () => {
  cleanup();
  await act(() => i18n.changeLanguage("en"));
  i18n.removeResourceBundle("de", "menus");
  i18n.removeResourceBundle("de", "common");
});

it("follows a language change in the header and in rows whose props stay the same", async () => {
  const row = showList();
  expect(screen.getByText("Title")).toBeTruthy();
  expect(row.textContent).toContain("This week");
  expect(screen.getByText("May 14, 2020")).toBeTruthy();

  await act(() => i18n.changeLanguage("de"));
  expect(screen.getByText("Titel")).toBeTruthy();
  expect(row.textContent).toContain("Diese Woche");
  expect(screen.getByText("14. Mai 2020")).toBeTruthy();
  expect(row.querySelector('[title="Weitere Optionen"]')).not.toBeNull();
});

it("keeps the radio's name, saved with the queue, in English", async () => {
  await act(() => i18n.changeLanguage("de"));
  fireEvent.contextMenu(showList());
  await act(async () => {
    fireEvent.click(screen.getByText("Zum Titelradio"));
  });
  expect(nav.navigateToMix).toHaveBeenCalledWith(
    "mix-1",
    expect.objectContaining({
      title: "Song Radio",
      subtitle: "Based on Band",
      radioOf: { kind: "track", name: "Song", artistName: "Band" },
    }),
  );
});
