import { describe, expect, it } from "vitest";
import { nextPreviewNotice } from "./previewNotice";
import type { StreamInfo } from "../types";

const full: StreamInfo = { url: "", assetPresentation: "FULL" };
const subPreview: StreamInfo = {
  url: "",
  assetPresentation: "PREVIEW",
  previewReason: "FULL_REQUIRES_SUBSCRIPTION",
};
const otherPreview: StreamInfo = {
  url: "",
  assetPresentation: "PREVIEW",
  previewReason: "FULL_REQUIRES_PURCHASE",
};

describe("nextPreviewNotice", () => {
  it("shows once for a subscription preview, then stays quiet", () => {
    const first = nextPreviewNotice(subPreview, true);
    expect(first).toEqual({ show: true, armed: false });
    expect(nextPreviewNotice(subPreview, first.armed).show).toBe(false);
  });

  it("re-arms after a full stream", () => {
    expect(nextPreviewNotice(full, false)).toEqual({
      show: false,
      armed: true,
    });
  });

  it("ignores other preview reasons and missing info", () => {
    expect(nextPreviewNotice(otherPreview, true)).toEqual({
      show: false,
      armed: true,
    });
    expect(nextPreviewNotice(null, false)).toEqual({
      show: false,
      armed: false,
    });
  });
});
