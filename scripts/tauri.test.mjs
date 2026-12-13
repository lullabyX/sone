import { describe, expect, it } from "vitest";
import { appImageRequested } from "./tauri.mjs";

describe("appImageRequested", () => {
  it("blocks an AppImage bundle in every flag form", () => {
    expect(appImageRequested(["build", "--bundles", "appimage"])).toBe(true);
    expect(appImageRequested(["build", "-b", "deb,appimage"])).toBe(true);
    expect(appImageRequested(["build", "--bundles", "deb", "AppImage"])).toBe(true);
    expect(appImageRequested(["build", "--bundles=rpm,appimage"])).toBe(true);
    expect(appImageRequested(["bundle", "--bundles", "appimage"])).toBe(true);
  });

  it("lets everything else through", () => {
    expect(appImageRequested(["build"])).toBe(false);
    expect(appImageRequested(["build", "--bundles", "deb,rpm"])).toBe(false);
    expect(appImageRequested(["build", "--no-bundle"])).toBe(false);
    expect(appImageRequested(["build", "-b", "deb", "--debug"])).toBe(false);
    expect(appImageRequested(["dev"])).toBe(false);
    expect(appImageRequested(["dev", "--bundles", "appimage"])).toBe(false);
    expect(appImageRequested([])).toBe(false);
  });
});
