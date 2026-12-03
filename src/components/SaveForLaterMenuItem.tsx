import { useEffect, useRef, useState } from "react";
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
  const { isSaved, save, unsave } = useSaveForLater();
  const { showToast } = useToast();
  const [pending, setPending] = useState(false);
  const pendingRef = useRef(false);
  const mountedRef = useRef(true);
  const saved = isSaved(target);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const handleClick = async () => {
    if (pendingRef.current) return;
    pendingRef.current = true;
    setPending(true);
    try {
      if (saved) {
        await unsave(target);
        showToast(`Removed "${label}" from Save for Later`);
      } else {
        await save(target);
        showToast(`Saved "${label}" for later`);
      }
    } catch {
      showToast("Failed to update Save for Later", "error");
    }
    pendingRef.current = false;
    if (!mountedRef.current) return;
    setPending(false);
    onDone();
  };

  return (
    <button className={className} onClick={handleClick} disabled={pending}>
      {pending ? (
        <Loader2
          size={18}
          className="shrink-0 text-th-text-muted animate-spin"
        />
      ) : saved ? (
        <BookmarkMinus size={18} className="shrink-0 text-th-accent" />
      ) : (
        <Bookmark size={18} className="shrink-0 text-th-text-muted" />
      )}
      <span>{saved ? "Remove from Save for Later" : "Save for Later"}</span>
    </button>
  );
}
