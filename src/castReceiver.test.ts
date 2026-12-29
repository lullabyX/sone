import { describe, it, expect, vi } from "vitest";
import { applyPlayMetadata } from "../cast-receiver/receiver.js";

function mockPlayerManager() {
  const info: { contentId: string; metadata?: unknown } = { contentId: "a" };
  return {
    info,
    getMediaInformation: vi.fn(() => info),
    setMediaInformation: vi.fn(),
  };
}

describe("applyPlayMetadata", () => {
  it("applies metadata from play customData", () => {
    const pm = mockPlayerManager();
    const data = { customData: { metadata: { title: "B" } } };

    expect(applyPlayMetadata(data, pm)).toBe(data);
    expect(pm.setMediaInformation).toHaveBeenCalledTimes(1);
    expect(pm.setMediaInformation).toHaveBeenCalledWith(
      expect.objectContaining({ metadata: { title: "B" } }),
    );
  });

  it("passes through play without customData", () => {
    const pm = mockPlayerManager();
    const data = { requestId: 1 };

    expect(applyPlayMetadata(data, pm)).toBe(data);
    expect(pm.setMediaInformation).not.toHaveBeenCalled();
  });
});
