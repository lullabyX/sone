import { openUrl } from "@tauri-apps/plugin-opener";
import i18n from "../i18n";
import type { StreamInfo } from "../types";

export const SUBSCRIPTION_URL = "https://account.tidal.com/subscription";

export const previewNote = () => i18n.t("player:preview.note");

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
  showToast(i18n.t("player:preview.notice"), "error", 15000, {
    label: i18n.t("player:preview.activate"),
    onClick: () => {
      openUrl(SUBSCRIPTION_URL).catch(() => {});
    },
  });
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
