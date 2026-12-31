import { useEffect, useRef, useState, type FormEvent } from "react";
import { Trans, useTranslation } from "react-i18next";
import { useAtomValue, useStore } from "jotai";
import { localDeletionAtom, localLibraryAtom } from "../../atoms/local";
import { useToast } from "../../contexts/ToastContext";
import { useEscapeDismiss } from "../../hooks/useEscapeDismiss";
import { deleteLocalMusic } from "../../lib/deleteLocalMusic";
import { DISMISS_PRIORITY } from "../../lib/dismissStack";

/** Any capitalisation, with or without the word's accents. */
const plain = (text: string): string =>
  text.trim().normalize("NFD").replace(/\p{M}/gu, "").toLowerCase();

interface DeleteLocalDataDialogProps {
  onCancel: () => void;
  onDeleted: () => void;
}

// Rendered inside the settings panel, like ContentOffDialog.
export default function DeleteLocalDataDialog({
  onCancel,
  onDeleted,
}: DeleteLocalDataDialogProps) {
  const { t } = useTranslation(["settings", "common", "menus"]);
  const store = useStore();
  const { showToast } = useToast();
  const busy = useAtomValue(localDeletionAtom) === "running";
  // As it was: a failed delete already empties the library.
  const [folders] = useState(
    () => store.get(localLibraryAtom)?.folders.length ?? 0,
  );
  const [typed, setTyped] = useState("");
  const [failed, setFailed] = useState(false);
  const fieldRef = useRef<HTMLInputElement>(null);
  const isOpen = useRef(false);

  useEffect(() => {
    isOpen.current = true;
    return () => {
      isOpen.current = false;
    };
  }, []);

  // The Delete button loses the focus while it is disabled.
  useEffect(() => {
    if (failed) fieldRef.current?.focus();
  }, [failed]);

  const cancel = () => {
    if (!busy) onCancel();
  };
  useEscapeDismiss(true, cancel, DISMISS_PRIORITY.modal);

  const word = t("deleteLocalData.confirmWord");
  const matches = plain(typed) === plain(word);

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    if (!matches || store.get(localDeletionAtom) === "running") return;
    setFailed(false);
    if (await deleteLocalMusic(store)) {
      showToast(t("deleteLocalData.deleted"));
      onDeleted();
    } else if (isOpen.current) {
      setFailed(true);
    } else {
      showToast(t("deleteLocalData.failed"), "error");
    }
  };

  return (
    <div
      className="fixed inset-0 z-10 bg-black/60 backdrop-blur-sm flex items-center justify-center animate-fadeIn"
      onClick={cancel}
    >
      <form
        role="dialog"
        aria-modal="true"
        aria-labelledby="delete-local-title"
        aria-describedby="delete-local-text"
        aria-busy={busy}
        onSubmit={(e) => void submit(e)}
        className="bg-th-elevated rounded-xl shadow-2xl border border-th-modal-edge max-w-[420px] w-[90%] p-6 settings-modal-anim"
        onClick={(e) => e.stopPropagation()}
      >
        <h3
          id="delete-local-title"
          className="text-lg font-semibold text-th-text-primary mb-2"
        >
          {t("deleteLocalData.title")}
        </h3>
        <div
          id="delete-local-text"
          className="flex flex-col gap-2 text-sm text-th-text-secondary mb-5"
        >
          <p>
            {folders === 0
              ? t("deleteLocalData.forgetsEverything")
              : t("deleteLocalData.forgetsFolders", { count: folders })}
          </p>
          <p>{t("deleteLocalData.filesStay")}</p>
        </div>
        <label
          htmlFor="delete-local-confirm"
          className="block text-[13px] text-th-text-primary mb-1.5"
        >
          <Trans
            t={t}
            i18nKey="deleteLocalData.typeToConfirm"
            values={{ word }}
            components={{ word: <strong /> }}
          />
        </label>
        <input
          ref={fieldRef}
          id="delete-local-confirm"
          type="text"
          autoFocus
          autoComplete="off"
          spellCheck={false}
          readOnly={busy}
          value={typed}
          onChange={(e) => setTyped(e.target.value)}
          className="w-full px-3 py-2.5 rounded-lg bg-th-inset border border-th-border-subtle text-sm text-th-text-primary focus:border-th-accent/50 focus:outline-none"
        />
        {failed && (
          <p role="alert" className="text-sm text-th-error mt-2">
            {t("deleteLocalData.failed")}
          </p>
        )}
        <div className="flex justify-end gap-3 mt-6">
          <button
            type="button"
            disabled={busy}
            className="px-4 py-2 rounded-lg text-sm font-medium text-th-text-secondary hover:text-th-text-primary hover:bg-th-hl-med transition-colors disabled:opacity-50"
            onClick={cancel}
          >
            {t("common:cancel")}
          </button>
          <button
            type="submit"
            disabled={!matches || busy}
            className="px-4 py-2 rounded-lg text-sm font-medium bg-th-error text-white hover:brightness-110 transition-all disabled:opacity-50"
          >
            {busy ? t("menus:deleting") : t("common:delete")}
          </button>
        </div>
      </form>
    </div>
  );
}
