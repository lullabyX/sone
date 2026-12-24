import { Pencil, Trash2, ListMusic, Loader2, X } from "lucide-react";
import {
  useState,
  useRef,
  useEffect,
  useCallback,
  startTransition,
} from "react";
import { useAtomValue, useSetAtom } from "jotai";
import { useTranslation } from "react-i18next";
import { useToast } from "../contexts/ToastContext";
import { useFolders } from "../hooks/useFolders";
import { useContextMenu } from "../hooks/useContextMenu";
import { useEscapeDismiss } from "../hooks/useEscapeDismiss";
import { DISMISS_PRIORITY } from "../lib/dismissStack";
import { replaceView } from "../lib/scrollMemory";
import { currentViewAtom } from "../atoms/navigation";
import { CreatePlaylistModal } from "./AddToPlaylistMenu";
import MenuPortal from "./MenuPortal";

interface FolderContextMenuProps {
  folderId: string;
  folderName: string;
  cursorPosition: { x: number; y: number };
  onClose: () => void;
}

// ─── Rename folder modal ──────────────────────────────────────

function RenameFolderModal({
  folderId,
  currentName,
  onClose,
}: {
  folderId: string;
  currentName: string;
  onClose: () => void;
}) {
  const { t } = useTranslation(["menus", "common"]);
  const { renameFolder } = useFolders();
  const { showToast } = useToast();

  const [name, setName] = useState(currentName);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const inputRef = useRef<HTMLInputElement>(null);

  // Auto-focus and select text
  useEffect(() => {
    const el = inputRef.current;
    if (el) {
      el.focus();
      el.select();
    }
  }, []);

  useEscapeDismiss(true, onClose, DISMISS_PRIORITY.contextMenu + 1);

  const canSave = name.trim().length > 0 && name.trim() !== currentName;

  const handleSave = useCallback(async () => {
    if (!canSave || saving) return;
    setError(null);
    setSaving(true);
    try {
      await renameFolder(folderId, name.trim());
      showToast(t("folder.renamed", { name: name.trim() }));
      onClose();
    } catch {
      setError(t("folder.renameFailed"));
      setSaving(false);
    }
  }, [canSave, saving, renameFolder, folderId, name, showToast, onClose, t]);

  return (
    <div
      className="fixed inset-0 z-[10000] flex items-center justify-center"
      style={{ animation: "fadeIn 0.15s ease-out" }}
    >
      {/* Backdrop */}
      <div
        className="absolute inset-0 bg-black/70 backdrop-blur-sm"
        onClick={onClose}
      />

      {/* Modal panel */}
      <div
        className="relative w-full max-w-[520px] bg-th-surface rounded-xl shadow-2xl border border-th-modal-edge overflow-hidden mx-4"
        style={{ animation: "slideUp 0.2s ease-out" }}
        onClick={(e) => e.stopPropagation()}
      >
        {/* Header */}
        <div className="flex items-center justify-between px-6 pt-6 pb-4">
          <h2 className="text-[18px] font-semibold text-th-text-primary">
            {t("folder.renameTitle")}
          </h2>
          <button
            className="p-1 text-th-text-muted hover:text-th-text-primary rounded-full transition-colors"
            onClick={onClose}
          >
            <X size={20} />
          </button>
        </div>

        {/* Body */}
        <div className="px-6 pb-2 flex flex-col gap-4">
          <div>
            <input
              ref={inputRef}
              type="text"
              placeholder={t("folder.namePlaceholder")}
              value={name}
              onChange={(e) => setName(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") handleSave();
              }}
              disabled={saving}
              className="w-full bg-transparent text-th-text-primary text-[15px] px-4 py-3.5 rounded-lg border border-th-inset-hover focus:border-th-text-faint focus:outline-none placeholder-th-text-faint transition-colors"
            />
          </div>

          {/* Error */}
          {error && <p className="text-[13px] text-th-error">{error}</p>}
        </div>

        {/* Footer */}
        <div className="flex justify-end px-6 pt-2 pb-6">
          <button
            onClick={handleSave}
            disabled={!canSave || saving}
            className="px-6 py-2.5 bg-th-accent text-th-on-accent text-[14px] font-semibold rounded-full hover:bg-th-accent-hover disabled:opacity-40 disabled:cursor-not-allowed transition-colors flex items-center gap-2"
          >
            {saving && <Loader2 size={16} className="animate-spin" />}
            {t("common:save")}
          </button>
        </div>
      </div>
    </div>
  );
}

// ─── Folder context menu ──────────────────────────────────────

export default function FolderContextMenu({
  folderId,
  folderName,
  cursorPosition,
  onClose,
}: FolderContextMenuProps) {
  const { t } = useTranslation(["menus", "common"]);
  const { deleteFolder, movePlaylistTo } = useFolders();
  const { showToast } = useToast();
  const currentView = useAtomValue(currentViewAtom);
  const setCurrentView = useSetAtom(currentViewAtom);

  const [showRename, setShowRename] = useState(false);
  const [showDeleteConfirm, setShowDeleteConfirm] = useState(false);
  useEscapeDismiss(
    showDeleteConfirm,
    () => setShowDeleteConfirm(false),
    DISMISS_PRIORITY.modal,
  );
  const [showCreatePlaylist, setShowCreatePlaylist] = useState(false);
  const [loadingAction, setLoadingAction] = useState<string | null>(null);

  const { menuRef, style } = useContextMenu({
    cursorPosition,
    suppressClose: showRename || showDeleteConfirm || showCreatePlaylist,
    onClose,
  });

  const isLoading = (action: string) => loadingAction === action;

  const handleDeleteFolder = useCallback(async () => {
    setLoadingAction("delete");
    try {
      await deleteFolder(folderId);
      showToast(t("folder.deleted", { name: folderName }));
      if (
        currentView.type === "libraryViewAll" &&
        currentView.folderId === folderId
      ) {
        const homeView = replaceView({ type: "home" });
        startTransition(() => setCurrentView(homeView));
      }
    } catch {
      showToast(t("folder.deleteFailed"), "error");
    }
    setLoadingAction(null);
    onClose();
  }, [
    deleteFolder,
    folderId,
    folderName,
    currentView,
    setCurrentView,
    onClose,
    showToast,
    t,
  ]);

  const menuItemClass =
    "w-full flex items-center gap-3 px-4 py-2.5 hover:bg-th-hl-faint transition-colors text-left text-[14px] text-th-text-secondary hover:text-th-text-primary";

  return (
    <MenuPortal>
      <div
        ref={menuRef}
        className="z-[9999] w-[240px] bg-th-surface rounded-xl border border-th-border-popover shadow-2xl shadow-black/60 overflow-hidden flex flex-col py-1"
        style={style}
        onClick={(e) => e.stopPropagation()}
        onContextMenu={(e) => e.stopPropagation()}
      >
        {/* Rename */}
        <button className={menuItemClass} onClick={() => setShowRename(true)}>
          <Pencil size={18} className="shrink-0 text-th-text-muted" />
          <span>{t("folder.rename")}</span>
        </button>

        {/* Create playlist */}
        <button
          className={menuItemClass}
          onClick={() => setShowCreatePlaylist(true)}
        >
          <ListMusic size={18} className="shrink-0 text-th-text-muted" />
          <span>{t("common:createPlaylist")}</span>
        </button>

        {/* Divider */}
        <div className="my-1 border-t border-th-inset" />

        {/* Delete folder */}
        <button
          className="w-full flex items-center gap-3 px-4 py-2.5 hover:bg-th-hl-faint transition-colors text-left text-[14px] text-th-error hover:text-th-error"
          onClick={() => setShowDeleteConfirm(true)}
          disabled={!!loadingAction}
        >
          <Trash2 size={18} className="shrink-0" />
          <span>{t("folder.delete")}</span>
        </button>
      </div>

      {/* Rename modal */}
      {showRename && (
        <RenameFolderModal
          folderId={folderId}
          currentName={folderName}
          onClose={() => {
            setShowRename(false);
            onClose();
          }}
        />
      )}

      {/* Create playlist modal */}
      {showCreatePlaylist && (
        <CreatePlaylistModal
          trackIds={[]}
          onClose={() => {
            setShowCreatePlaylist(false);
            onClose();
          }}
          onCreated={async (playlist) => {
            setShowCreatePlaylist(false);
            try {
              await movePlaylistTo({
                playlistUuid: playlist.uuid,
                targetFolderId: folderId,
                playlistSnapshot: {
                  title: playlist.title,
                  image: playlist.image,
                  creatorName: playlist.creator?.name,
                },
              });
            } catch {
              showToast(t("folder.playlistNotMoved"), "error");
            }
            onClose();
          }}
        />
      )}

      {/* Delete confirmation modal */}
      {showDeleteConfirm && (
        <div
          className="fixed inset-0 z-[10000] bg-black/60 backdrop-blur-sm flex items-center justify-center"
          onClick={() => setShowDeleteConfirm(false)}
        >
          <div
            className="bg-th-elevated rounded-xl shadow-2xl border border-th-modal-edge max-w-[400px] w-[90%] p-6"
            onClick={(e) => e.stopPropagation()}
          >
            <h3 className="text-lg font-semibold text-th-text-primary mb-2">
              {t("folder.deleteTitle")}
            </h3>
            <p className="text-sm text-th-text-secondary mb-6">
              {t("folder.deleteMessage", { name: folderName })}
            </p>
            <div className="flex justify-end gap-3">
              <button
                className="px-4 py-2 rounded-lg text-sm font-medium text-th-text-secondary hover:text-th-text-primary hover:bg-th-hl-med transition-colors"
                onClick={() => setShowDeleteConfirm(false)}
              >
                {t("common:cancel")}
              </button>
              <button
                className="px-4 py-2 rounded-lg text-sm font-medium bg-th-error text-white hover:brightness-110 transition-all disabled:opacity-50"
                onClick={handleDeleteFolder}
                disabled={!!loadingAction}
              >
                {isLoading("delete") ? t("deleting") : t("common:delete")}
              </button>
            </div>
          </div>
        </div>
      )}
    </MenuPortal>
  );
}
