import { beforeEach, expect, it, vi } from "vitest";
import { fireEvent, screen, within } from "@testing-library/react";
import { pagesVersionAtom } from "../../atoms/language";
import type { HomePageResponse } from "../../types";
import TvPageScreen from "./TvPageScreen";
import { mkTrack, renderTv, setupTvTest, signedIn } from "./tvTestUtils";

setupTvTest();
const api = vi.hoisted(() => ({
  getPageSection: vi.fn(
    (_apiPath: string): Promise<HomePageResponse> => new Promise(() => {}),
  ),
}));
vi.mock("../../api/tidal", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../api/tidal")>()),
  ...api,
}));

beforeEach(() => {
  for (const m of Object.values(api)) m.mockReset();
});

const loud = { id: 5, title: "Loud", cover: "c", explicit: true };

it("Explore rows badge explicit albums, as the desktop's sub-page rows", async () => {
  api.getPageSection.mockResolvedValue({
    tabs: [],
    sections: [
      {
        title: "New albums",
        sectionType: "ALBUM_LIST",
        items: [loud],
        hasMore: false,
      },
      {
        title: "More",
        sectionType: "ALBUM_LIST",
        items: [{ id: 6, title: "Quiet", cover: "c" }],
        hasMore: false,
      },
    ],
  } as HomePageResponse);
  renderTv(<TvPageScreen title="Pop" apiPath="pages/pop" />);
  expect(
    within((await screen.findByText("Loud")).closest("button")!).getByText("E"),
  ).toBeTruthy();
});

it("a View all grid goes without, as the desktop's", async () => {
  api.getPageSection.mockResolvedValue({
    tabs: [],
    sections: [
      {
        title: "New albums",
        sectionType: "ALBUM_LIST",
        items: [loud],
        hasMore: false,
      },
    ],
  } as HomePageResponse);
  renderTv(<TvPageScreen title="New albums" apiPath="pages/x" all />);
  expect(
    within((await screen.findByText("Loud")).closest("button")!).queryByText(
      "E",
    ),
  ).toBeNull();
});

it("is headed by its own title once the language was switched", async () => {
  const track = mkTrack(1);
  api.getPageSection.mockResolvedValue({
    title: "Neue Titel",
    tabs: [],
    sections: [
      { title: "", sectionType: "TRACK_LIST", items: [track], hasMore: false },
    ],
  } as HomePageResponse);
  const heading = () => screen.findByRole("heading", { level: 1 });
  const page = <TvPageScreen title="New songs" apiPath="pages/x" all />;
  const before = renderTv(page);
  expect((await heading()).textContent).toBe("New songs");
  before.unmount();

  const store = signedIn(42);
  store.set(pagesVersionAtom, 1);
  const { nav, unmount } = renderTv(page, { store });
  expect((await heading()).textContent).toBe("Neue Titel");
  fireEvent.click(screen.getByText("T1").closest("button")!);
  expect(vi.mocked(nav.run).mock.lastCall![1]!.name).toBe("Neue Titel");
  unmount();

  // A title of SONE's own is translated already.
  renderTv(
    <TvPageScreen title="Entdecken" queueName="Explore" apiPath="pages/x" />,
    { store },
  );
  expect((await heading()).textContent).toBe("Entdecken");
});
