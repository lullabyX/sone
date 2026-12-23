import { useTranslation } from "react-i18next";
import { Bookmark } from "lucide-react";
import { useAtomValue } from "jotai";
import { currentViewAtom } from "../atoms/navigation";
import { useNavigation } from "../hooks/useNavigation";
import { useSaveForLater } from "../hooks/useSaveForLater";

export default function SaveForLaterNavButton({
  isCollapsed,
}: {
  isCollapsed: boolean;
}) {
  const { t } = useTranslation();
  const { navigateToSaveForLater } = useNavigation();
  const currentView = useAtomValue(currentViewAtom);
  const { count } = useSaveForLater();

  return (
    <button
      onClick={navigateToSaveForLater}
      className={`relative w-full flex items-center gap-3 px-2.5 py-2.5 rounded-md transition-colors duration-150 group ${
        currentView.type === "saveForLater"
          ? "text-th-text-primary bg-th-hl-med"
          : "text-th-text-secondary hover:text-th-text-primary hover:bg-th-border-subtle"
      } ${isCollapsed ? "justify-center px-0" : ""}`}
      title={t("saveForLater.page")}
    >
      <Bookmark size={20} strokeWidth={2} />
      {!isCollapsed && (
        <span className="font-semibold text-sm whitespace-nowrap">
          {t("saveForLater.page")}
        </span>
      )}
      {!isCollapsed && count > 0 && (
        <span className="ml-auto text-[12px] text-th-text-muted tabular-nums">
          {count}
        </span>
      )}
    </button>
  );
}
