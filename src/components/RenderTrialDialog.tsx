import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  confirmRenderMode,
  getRenderReverted,
  getRenderTrial,
  revertRenderMode,
  type ActiveTrial,
} from "../api/render";
import { useToast } from "../contexts/ToastContext";
import i18n from "../i18n";
import { useEscapeDismiss } from "../hooks/useEscapeDismiss";
import { DISMISS_PRIORITY } from "../lib/dismissStack";

export default function RenderTrialDialog() {
  const { t } = useTranslation("settings");
  const [trial, setTrial] = useState<ActiveTrial | null>(null);
  const [now, setNow] = useState(0);
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<"keep" | "revert" | null>(null);
  const tickRef = useRef<ReturnType<typeof setInterval>>(undefined);
  const { showToast } = useToast();

  useEffect(() => {
    let cancelled = false;
    getRenderTrial()
      .then((active) => {
        if (cancelled || !active) return;
        setNow(Date.now());
        setTrial(active);
        tickRef.current = setInterval(() => setNow(Date.now()), 1000);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
      clearInterval(tickRef.current);
    };
  }, []);

  useEffect(() => {
    getRenderReverted()
      .then((mode) => {
        if (!mode) return;
        showToast(
          mode === "auto"
            ? i18n.t("settings:rendering.trial.revertedToAuto")
            : i18n.t("settings:rendering.trial.reverted", {
                mode: mode.toUpperCase(),
              }),
        );
      })
      .catch(() => {});
  }, [showToast]);

  // A trial needs an explicit answer; swallow Escape so nothing underneath closes.
  useEscapeDismiss(!!trial, () => {}, DISMISS_PRIORITY.contextMenu + 1);

  if (!trial) return null;

  const seconds = Math.max(0, Math.ceil((trial.deadlineMs - now) / 1000));

  const keep = () => {
    setBusy(true);
    setFailure(null);
    confirmRenderMode()
      .then(() => {
        clearInterval(tickRef.current);
        setTrial(null);
      })
      .catch(() => {
        setBusy(false);
        setFailure("keep");
      });
  };

  const revert = () => {
    setBusy(true);
    setFailure(null);
    revertRenderMode().catch(() => {
      setBusy(false);
      setFailure("revert");
    });
  };

  return (
    <div className="fixed inset-0 z-[10001] bg-black/60 backdrop-blur-sm flex items-center justify-center animate-fadeIn">
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby="render-trial-title"
        className="bg-th-elevated rounded-xl shadow-2xl border border-th-modal-edge max-w-[400px] w-[90%] p-6 settings-modal-anim"
      >
        <h3
          id="render-trial-title"
          className="text-lg font-semibold text-th-text-primary mb-2"
        >
          {trial.unprompted
            ? t("rendering.trial.gpuTitle")
            : t("rendering.trial.title")}
        </h3>
        <p className="text-sm text-th-text-secondary mb-6">
          {trial.revertTo === "auto"
            ? t("rendering.trial.revertingToAuto", { seconds })
            : t("rendering.trial.reverting", {
                mode: trial.revertTo.toUpperCase(),
                seconds,
              })}
        </p>
        {failure && (
          <p className="text-sm text-th-error -mt-4 mb-4">
            {t(`rendering.trial.${failure}Failed`)}
          </p>
        )}
        <div className="flex justify-end gap-3">
          <button
            disabled={busy}
            className="px-4 py-2 rounded-lg text-sm font-medium text-th-text-secondary hover:text-th-text-primary hover:bg-th-hl-med transition-colors disabled:opacity-50"
            onClick={revert}
          >
            {t("rendering.trial.revert")}
          </button>
          <button
            autoFocus
            disabled={busy}
            className="px-4 py-2 rounded-lg text-sm font-medium bg-th-accent text-th-on-accent hover:brightness-110 transition-all disabled:opacity-50"
            onClick={keep}
          >
            {t("rendering.trial.keep")}
          </button>
        </div>
      </div>
    </div>
  );
}
