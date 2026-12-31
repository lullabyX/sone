import { HardDrive } from "lucide-react";
import { useTranslation } from "react-i18next";
import { useAtom } from "jotai";
import { localLoadFailedAtom } from "../../atoms/local";
import { DetailPageSkeleton } from "../PageSkeleton";

/** What the local pages show until there is a library. */
export default function LocalNotLoaded({
  type,
}: {
  type: "favorites" | "album";
}) {
  const { t } = useTranslation("library");
  const [failed, setFailed] = useAtom(localLoadFailedAtom);
  if (!failed) return <DetailPageSkeleton type={type} />;

  return (
    <div className="h-full page-gradient flex items-center justify-center">
      <div className="flex flex-col items-center gap-4 text-center px-8">
        <HardDrive size={48} className="text-th-text-disabled" />
        <p className="text-th-text-primary font-semibold text-lg">
          {t("local.loadFailed")}
        </p>
        <button
          onClick={() => setFailed(false)}
          className="mt-2 px-6 py-2 bg-th-accent text-th-on-accent rounded-full text-sm font-bold hover:brightness-110 transition-[filter] duration-150"
        >
          {t("local.tryAgain")}
        </button>
      </div>
    </div>
  );
}
