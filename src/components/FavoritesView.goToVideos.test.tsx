import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { Provider, createStore } from "jotai";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => Promise.resolve(undefined)),
}));

vi.mock("../hooks/useAuth", () => ({
  useAuth: () => ({ authTokens: { user_id: 1 } }),
}));

const navigateToExplore = vi.fn();
const navigateToExplorePage = vi.fn();
vi.mock("../hooks/useNavigation", () => ({
  useNavigation: () => ({ navigateToExplore, navigateToExplorePage }),
}));

vi.mock("../hooks/usePlaybackActions", () => ({
  usePlaybackActions: () => ({}),
}));

vi.mock("../hooks/useFavorites", () => ({
  useFavorites: () => ({ favoriteVideoIds: new Set() }),
}));

vi.mock("../contexts/ToastContext", () => ({
  useToast: () => ({ showToast: vi.fn() }),
}));

vi.mock("./TrackList", () => ({ default: () => null }));

const getPageSection = vi.fn();
vi.mock("../api/tidal", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../api/tidal")>()),
  getFavoriteTracks: vi.fn(() =>
    Promise.resolve({ items: [], totalNumberOfItems: 0, offset: 0, limit: 50 }),
  ),
  getFavoriteVideos: vi.fn(() => Promise.resolve([])),
  getPageSection: (path: string) => getPageSection(path),
}));

import FavoritesView from "./FavoritesView";

function exploreLinks(...items: unknown[]) {
  getPageSection.mockResolvedValue({
    sections: [{ title: "", sectionType: "PAGE_LINKS", items }],
  });
}

async function clickGoToVideos() {
  render(
    <Provider store={createStore()}>
      <FavoritesView onBack={() => {}} />
    </Provider>,
  );
  fireEvent.click(await screen.findByRole("button", { name: "Videos" }));
  fireEvent.click(await screen.findByRole("button", { name: "Go to videos" }));
}

describe("Go to videos", () => {
  beforeEach(() => vi.clearAllMocks());
  afterEach(cleanup);

  it("opens the videos page when its Explore link is translated", async () => {
    exploreLinks(
      { title: "Nowe", apiPath: "pages/new", icon: "new" },
      { title: "Wideo", apiPath: "pages/videos", icon: "videos" },
    );
    await clickGoToVideos();
    await waitFor(() =>
      expect(navigateToExplorePage).toHaveBeenCalledWith(
        "pages/videos",
        "Wideo",
      ),
    );
    expect(navigateToExplore).not.toHaveBeenCalled();
  });

  it("opens Explore when there is no videos link", async () => {
    exploreLinks({ title: "Nowe", apiPath: "pages/new", icon: "new" });
    await clickGoToVideos();
    await waitFor(() => expect(navigateToExplore).toHaveBeenCalled());
    expect(navigateToExplorePage).not.toHaveBeenCalled();
  });
});
