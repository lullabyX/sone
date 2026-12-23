import { Compass } from "lucide-react";
import { useTranslation } from "react-i18next";
import { useNavigation } from "../hooks/useNavigation";

export default function NotFoundPage() {
  const { t } = useTranslation("browse");
  const { navigateHome } = useNavigation();

  return (
    <div className="h-full page-gradient flex items-center justify-center">
      <div className="flex flex-col items-center gap-4 text-center px-8">
        <Compass size={48} className="text-th-text-disabled" />
        <p className="text-th-text-primary font-semibold text-lg">
          {t("notFound.title")}
        </p>
        <p className="text-th-text-muted text-sm max-w-md">
          {t("notFound.message")}
        </p>
        <button
          onClick={navigateHome}
          className="mt-2 px-6 py-2 bg-th-accent text-th-on-accent rounded-full text-sm font-bold hover:bg-th-accent-hover hover:scale-105 transition-[transform,background-color]"
        >
          {t("notFound.goHome")}
        </button>
      </div>
    </div>
  );
}
