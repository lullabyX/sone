import i18n from "../../i18n";
import { isNetworkError, safeErrorMessage } from "../../lib/errorUtils";

export const offlineText = () => i18n.t("tv:offline");

/** A TV screen's error line: plain words when offline instead of the raw
 *  request error, else the error's own message or `fallback`. */
export function tvErrorText(e: unknown, fallback: string): string {
  return isNetworkError(e) ? offlineText() : safeErrorMessage(e, fallback);
}
