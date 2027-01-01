import { Folder, FolderPlus, X } from "lucide-react";
import { useEffect, useRef } from "react";
import { useTranslation } from "react-i18next";
import { useAtomValue } from "jotai";
import { pickLocalFolder, removeLocalFolder } from "../../api/local";
import { localLibraryAtom } from "../../atoms/local";
import { useToast } from "../../contexts/ToastContext";
import { useEscapeDismiss } from "../../hooks/useEscapeDismiss";
import MenuPortal from "../MenuPortal";

export function AddFolderButton() {
  const { t } = useTranslation(["library", "common"]);
  const { showToast } = useToast();
  const picking = useRef(false);

  const add = async () => {
    if (picking.current) return;
    picking.current = true;
    try {
      await pickLocalFolder({
        title: t("local.addFolder"),
        accept: t("action.add"),
        cancel: t("common:cancel"),
      });
    } catch {
      showToast(t("local.addFolderFailed"), "error");
    } finally {
      picking.current = false;
    }
  };

  return (
    <button
      onClick={() => void add()}
      className="flex items-center gap-2 px-6 py-2.5 bg-th-accent text-th-on-accent font-bold text-sm rounded-full hover:brightness-110 transition-[filter] duration-150"
    >
      <FolderPlus size={18} />
      {t("local.addFolder")}
    </button>
  );
}

/** A long path is cut before its last folder, which tells paths apart. */
function FolderPath({ path }: { path: string }) {
  const last = path.lastIndexOf("/");
  return (
    <div className="flex text-[14px] text-th-text-primary">
      <span className="truncate">{path.slice(0, last)}</span>
      <span className="shrink-0 max-w-[80%] truncate">{path.slice(last)}</span>
    </div>
  );
}

export default function LocalFoldersDialog({
  onClose,
}: {
  onClose: () => void;
}) {
  const { t } = useTranslation(["library", "common"]);
  const folders = useAtomValue(localLibraryAtom)?.folders ?? [];
  const { showToast } = useToast();
  const panelRef = useRef<HTMLDivElement>(null);
  useEscapeDismiss(true, onClose);

  useEffect(() => {
    const panel = panelRef.current;
    if (!panel) return;
    const opener = document.activeElement;
    panel.focus();

    // On the document: removing a folder drops the focus out of the panel.
    const keepTabInside = (e: KeyboardEvent) => {
      if (e.key !== "Tab") return;
      const buttons = [...panel.querySelectorAll("button")];
      const at = buttons.findIndex((b) => b === document.activeElement);
      const leaving = e.shiftKey
        ? at <= 0
        : at === -1 || at === buttons.length - 1;
      if (!leaving) return;
      e.preventDefault();
      buttons[e.shiftKey ? buttons.length - 1 : 0]?.focus();
    };
    document.addEventListener("keydown", keepTabInside);
    return () => {
      document.removeEventListener("keydown", keepTabInside);
      if (opener instanceof HTMLElement) opener.focus();
    };
  }, []);

  const remove = async (folderId: number) => {
    try {
      await removeLocalFolder(folderId);
    } catch {
      showToast(t("local.removeFolderFailed"), "error");
    }
  };

  return (
    <MenuPortal>
      <div
        className="fixed inset-0 z-[100] bg-black/60 flex items-center justify-center animate-fadeIn"
        onClick={onClose}
      >
        <div
          ref={panelRef}
          tabIndex={-1}
          role="dialog"
          aria-modal="true"
          aria-labelledby="local-folders-title"
          className="bg-th-elevated rounded-xl shadow-2xl border border-th-modal-edge w-[560px] max-w-[90%] max-h-[80%] flex flex-col p-6 outline-none settings-modal-anim"
          onClick={(e) => e.stopPropagation()}
        >
          <div className="flex items-center justify-between mb-1">
            <h3
              id="local-folders-title"
              className="text-lg font-semibold text-th-text-primary"
            >
              {t("local.foldersTitle")}
            </h3>
            <button
              onClick={onClose}
              aria-label={t("common:close")}
              className="p-1.5 rounded-full text-th-text-muted hover:text-th-text-primary hover:bg-th-hl-med transition-colors"
            >
              <X size={18} />
            </button>
          </div>
          <p className="text-sm text-th-text-secondary mb-4">
            {t("local.foldersHint")}
          </p>

          <ul className="flex flex-col gap-1 min-h-0 overflow-y-auto scrollbar-thin scrollbar-thumb-th-button scrollbar-track-transparent">
            {folders.map((folder) => (
              <li
                key={folder.id}
                title={folder.path}
                className="flex items-center gap-3 px-3 py-2.5 rounded-lg bg-th-hl-faint"
              >
                <Folder size={20} className="shrink-0 text-th-text-muted" />
                <div className="min-w-0 flex-1">
                  <FolderPath path={folder.path} />
                  <div
                    className={`text-[12px] ${folder.connected ? "text-th-text-muted" : "text-th-warning"}`}
                  >
                    {folder.connected
                      ? t("local.songCount", { count: folder.songCount })
                      : t("local.folderNotConnected")}
                  </div>
                </div>
                <button
                  onClick={() => void remove(folder.id)}
                  aria-label={t("local.removeFolder", { path: folder.path })}
                  className="shrink-0 px-3 py-1.5 rounded-lg text-[13px] font-medium text-th-text-secondary hover:text-th-text-primary hover:bg-th-hl-med transition-colors"
                >
                  {t("common:remove")}
                </button>
              </li>
            ))}
          </ul>

          <div className="flex items-center justify-between gap-4 mt-5">
            <p className="text-[13px] text-th-text-muted">
              {t("local.removeKeepsFiles")}
            </p>
            <AddFolderButton />
          </div>
        </div>
      </div>
    </MenuPortal>
  );
}
