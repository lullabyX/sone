import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Bookmark, BookmarkMinus, Loader2 } from "lucide-react";
import { useToast } from "../contexts/ToastContext";
import { useSaveForLater } from "../hooks/useSaveForLater";
import type { SaveForLaterRef } from "../lib/saveForLater";

interface SaveForLaterMenuItemProps {
  target: SaveForLaterRef;
  label: string;
  className: string;
  onDone: () => void;
}

export default function SaveForLaterMenuItem({
  target,
  label,
  className,
  onDone,
}: SaveForLaterMenuItemProps) {
  const { t } = useTranslation();
  const { isSaved, save, unsave } = useSaveForLater();
  const { showToast } = useToast();
  const [pendingAction, setPendingAction] = useState<"save" | "unsave" | null>(
    null,
  );
  const pendingRef = useRef(false);
  const mountedRef = useRef(true);
  const saved = isSaved(target);
  const pending = pendingAction !== null;
  const showSaved = pending ? pendingAction === "unsave" : saved;

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const handleClick = async () => {
    if (pendingRef.current) return;
    pendingRef.current = true;
    setPendingAction(saved ? "unsave" : "save");
    try {
      if (saved) {
        await unsave(target);
        showToast(t("saveForLater.removed", { title: label }));
      } else {
        await save(target);
        showToast(t("saveForLater.saved", { title: label }));
      }
    } catch {
      showToast(t("saveForLater.failed"), "error");
    }
    pendingRef.current = false;
    if (!mountedRef.current) return;
    setPendingAction(null);
    onDone();
  };

  return (
    <button className={className} onClick={handleClick} disabled={pending}>
      {pending ? (
        <Loader2
          size={18}
          className="shrink-0 text-th-text-muted animate-spin"
        />
      ) : showSaved ? (
        <BookmarkMinus size={18} className="shrink-0 text-th-accent" />
      ) : (
        <Bookmark size={18} className="shrink-0 text-th-text-muted" />
      )}
      <span>{t(showSaved ? "saveForLater.remove" : "saveForLater.add")}</span>
    </button>
  );
}
