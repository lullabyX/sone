import { openUrl } from "@tauri-apps/plugin-opener";
import type { StreamInfo } from "../types";

export const SUBSCRIPTION_URL = "https://account.tidal.com/subscription";
export const PREVIEW_NOTE = "30-second preview · Subscription not active";

type ShowToast = (
  message: string,
  type?: "success" | "error" | "info",
  duration?: number,
  action?: { label: string; onClick: () => void },
) => void;

export function isSubscriptionPreview(
  info: StreamInfo | null | undefined,
): boolean {
  return (
    info?.assetPresentation === "PREVIEW" &&
    info.previewReason === "FULL_REQUIRES_SUBSCRIPTION"
  );
}

export function showPreviewToast(showToast: ShowToast) {
  showToast(
    "Your TIDAL subscription isn't active, so only 30-second low-quality previews will play.",
    "error",
    15000,
    {
      label: "Activate",
      onClick: () => {
        openUrl(SUBSCRIPTION_URL).catch(() => {});
      },
    },
  );
}

/** Toast once per run of subscription previews; a full stream re-arms it. */
export function nextPreviewNotice(
  info: StreamInfo | null,
  armed: boolean,
): { show: boolean; armed: boolean } {
  if (!info) return { show: false, armed };
  if (info.assetPresentation !== "PREVIEW") return { show: false, armed: true };
  if (!isSubscriptionPreview(info)) return { show: false, armed };
  return { show: armed, armed: false };
}
