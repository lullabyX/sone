import { describe, expect, it } from "vitest";
import { bundleRequested } from "./tauri.mjs";

describe("bundleRequested", () => {
  it("blocks every package build", () => {
    expect(bundleRequested(["build"])).toBe(true);
    expect(bundleRequested(["build", "--bundles", "deb,rpm"])).toBe(true);
    expect(bundleRequested(["build", "--bundles", "appimage"])).toBe(true);
    expect(bundleRequested(["build", "--debug"])).toBe(true);
    expect(bundleRequested(["bundle", "--bundles", "deb"])).toBe(true);
  });

  it("lets binary-only builds and everything else through", () => {
    expect(bundleRequested(["build", "--no-bundle"])).toBe(false);
    expect(bundleRequested(["build", "--debug", "--no-bundle"])).toBe(false);
    expect(bundleRequested(["dev"])).toBe(false);
    expect(bundleRequested(["--version"])).toBe(false);
    expect(bundleRequested([])).toBe(false);
  });
});
