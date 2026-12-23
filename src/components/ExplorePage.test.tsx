import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";

vi.mock("../hooks/useNavigation", () => ({
  useNavigation: () => ({ navigateToExplorePage: vi.fn() }),
}));

const getPageSection = vi.fn();
vi.mock("../api/tidal", () => ({
  getPageSection: (path: string) => getPageSection(path),
}));

import ExplorePage from "./ExplorePage";

async function renderLink(item: { title: string; icon?: string }) {
  getPageSection.mockResolvedValue({
    sections: [
      {
        title: "Więcej",
        sectionType: "PAGE_LINKS",
        items: [{ apiPath: "pages/link", ...item }],
      },
    ],
  });
  render(<ExplorePage />);
  return screen.findByRole("button", { name: item.title });
}

const iconClass = (link: HTMLElement) =>
  link.querySelector("svg")?.getAttribute("class") ?? "";

describe("Explore link icons", () => {
  beforeEach(() => {
    vi.spyOn(console, "log").mockImplementation(() => {});
  });
  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it.each([
    ["Nowe", "new", "lucide-calendar"],
    ["Najlepsze", "top", "lucide-trophy"],
    ["Wideo", "videos", "lucide-square-play"],
    ["HiRes", "hires", "lucide-chart-no-axes-column"],
    ["Bez wulgaryzmów", "clean_content", "lucide-shield-check"],
  ])(
    "shows the icon for %s by its icon name",
    async (title, icon, expected) => {
      expect(iconClass(await renderLink({ title, icon }))).toContain(expected);
    },
  );

  it.each([
    ["Staff Picks", "lucide-star"],
    ["Creator Hub", "lucide-users"],
  ])("still matches %s by title", async (title, expected) => {
    const link = await renderLink({ title, icon: "unlisted" });
    expect(iconClass(link)).toContain(expected);
  });

  it("falls back to the item's own image for an unknown icon name", async () => {
    const link = await renderLink({ title: "Coś", icon: "unlisted" });
    expect(link.querySelector("svg")).toBeNull();
    expect(link.querySelector("img")?.getAttribute("src")).toBe("unlisted");
  });

  it("shows the music icon for a link without an icon", async () => {
    expect(iconClass(await renderLink({ title: "Coś" }))).toContain(
      "lucide-music",
    );
  });
});
