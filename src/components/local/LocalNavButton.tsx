import { HardDrive } from "lucide-react";
import { useTranslation } from "react-i18next";
import { useAtomValue } from "jotai";
import { currentViewAtom } from "../../atoms/navigation";
import { useNavigation } from "../../hooks/useNavigation";

export default function LocalNavButton({
  isCollapsed,
}: {
  isCollapsed: boolean;
}) {
  const { t } = useTranslation();
  const { navigateToLocal } = useNavigation();
  const { type } = useAtomValue(currentViewAtom);

  return (
    <button
      onClick={() => navigateToLocal()}
      className={`relative w-full flex items-center gap-3 px-2.5 py-2.5 rounded-md transition-colors duration-150 group ${
        type === "local" || type === "localAlbum"
          ? "text-th-text-primary bg-th-hl-med"
          : "text-th-text-secondary hover:text-th-text-primary hover:bg-th-border-subtle"
      } ${isCollapsed ? "justify-center px-0" : ""}`}
      title={t("local")}
    >
      <HardDrive size={20} strokeWidth={2} />
      {!isCollapsed && (
        <span className="font-semibold text-sm whitespace-nowrap">
          {t("local")}
        </span>
      )}
    </button>
  );
}
