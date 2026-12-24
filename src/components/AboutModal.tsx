import { useState, useEffect, useRef, type ReactNode } from "react";
import { Trans, useTranslation } from "react-i18next";
import { getVersion } from "@tauri-apps/api/app";
import { openUrl } from "@tauri-apps/plugin-opener";
import { X, Heart, CircleDot } from "lucide-react";
import { useEscapeDismiss } from "../hooks/useEscapeDismiss";
import { DISMISS_PRIORITY } from "../lib/dismissStack";
import { REPO_URL } from "../lib/projectLinks";
import { AUTOEQ, OPRA, OPRA_LICENSE, ORATORY } from "./equalizer/links";

interface AboutModalProps {
  open: boolean;
  onClose: () => void;
}

const RELEASES_URL = `${REPO_URL}/releases`;
const ISSUES_URL = `${REPO_URL}/issues`;
const LICENSE_URL = `${REPO_URL}/blob/master/LICENSE`;
const AUTHOR_URL = "https://github.com/lullabyX";
const PATREON_URL = "https://patreon.com/lullabyX";

const openExternal = (url: string) => {
  openUrl(url).catch(() => {});
};

const SourceLink = ({
  href,
  children,
}: {
  href: string;
  children?: ReactNode;
}) => (
  <button
    onClick={() => openExternal(href)}
    className="text-th-text-secondary hover:text-th-accent transition-colors"
  >
    {children}
  </button>
);

const GithubMark = ({ size = 14 }: { size?: number }) => (
  <svg
    viewBox="0 0 16 16"
    width={size}
    height={size}
    fill="currentColor"
    aria-hidden="true"
  >
    <path d="M8 0C3.58 0 0 3.58 0 8c0 3.54 2.29 6.53 5.47 7.59.4.07.55-.17.55-.38 0-.19-.01-.82-.01-1.49-2.01.37-2.53-.49-2.69-.94-.09-.23-.48-.94-.82-1.13-.28-.15-.68-.52-.01-.53.63-.01 1.08.58 1.23.82.72 1.21 1.87.87 2.33.66.07-.52.28-.87.51-1.07-1.78-.2-3.64-.89-3.64-3.95 0-.87.31-1.59.82-2.15-.08-.2-.36-1.02.08-2.12 0 0 .67-.21 2.2.82.64-.18 1.32-.27 2-.27.68 0 1.36.09 2 .27 1.53-1.04 2.2-.82 2.2-.82.44 1.1.16 1.92.08 2.12.51.56.82 1.27.82 2.15 0 3.07-1.87 3.75-3.65 3.95.29.25.54.73.54 1.48 0 1.07-.01 1.93-.01 2.2 0 .21.15.46.55.38A8.01 8.01 0 0016 8c0-4.42-3.58-8-8-8z" />
  </svg>
);

export default function AboutModal({ open, onClose }: AboutModalProps) {
  const { t } = useTranslation("browse");
  const panelRef = useRef<HTMLDivElement>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  const [version, setVersion] = useState("");

  useEffect(() => {
    if (!open) return;
    getVersion()
      .then(setVersion)
      .catch(() => {});
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const handler = (e: MouseEvent) => {
      if (panelRef.current && !panelRef.current.contains(e.target as Node)) {
        onClose();
      }
    };
    document.addEventListener("mousedown", handler);
    return () => document.removeEventListener("mousedown", handler);
  }, [open, onClose]);

  // So that the keyboard scrolls it and gets to its links.
  useEffect(() => {
    if (open) scrollRef.current?.focus();
  }, [open]);

  useEscapeDismiss(open, onClose, DISMISS_PRIORITY.modal);

  if (!open) return null;

  return (
    <div className="fixed inset-0 z-50 flex flex-col items-center bg-black/60 backdrop-blur-sm">
      {/* In the middle, but clear of the window's buttons and the player bar. */}
      <div className="flex-1 min-h-10" />
      <div
        ref={panelRef}
        className="w-[420px] max-w-[calc(100%-32px)] min-h-0 bg-th-elevated rounded-xl shadow-2xl border border-th-modal-edge flex flex-col overflow-hidden"
        style={{ animation: "slideUp 0.2s ease-out" }}
      >
        {/* Header */}
        <div className="shrink-0 flex items-center justify-end px-3 pt-3">
          <button
            onClick={onClose}
            className="w-8 h-8 rounded-full flex items-center justify-center hover:bg-th-inset transition-colors text-th-text-muted hover:text-th-text-primary"
          >
            <X size={18} />
          </button>
        </div>

        <div
          ref={scrollRef}
          tabIndex={-1}
          className="min-h-0 -mt-1 overflow-y-auto custom-scrollbar outline-none"
        >
          {/* Identity */}
          <div className="flex flex-col items-center px-5 pb-4">
            <img
              src="/sone-icon.png"
              alt=""
              className="w-16 h-16 rounded-2xl mb-3"
              draggable={false}
            />
            <h2 className="text-[20px] font-bold text-th-text-primary tracking-tight">
              SONE
            </h2>
            <div className="mt-1 flex items-center gap-2 text-[12px] text-th-text-muted">
              <button
                onClick={() => openExternal(RELEASES_URL)}
                className="hover:text-th-accent transition-colors"
                title={t("about.viewReleases")}
              >
                {version ? `v${version}` : "—"}
              </button>
              <span className="text-th-text-muted/60">·</span>
              <button
                onClick={() => openExternal(LICENSE_URL)}
                className="hover:text-th-accent transition-colors"
                title={t("about.viewLicense")}
              >
                GPL-3.0
              </button>
            </div>
            <p className="mt-2 text-[12px] text-th-text-muted text-center">
              {t("about.tagline")}
            </p>
            <p className="mt-1 text-[11px] text-th-text-muted text-center">
              {t("about.author")} ·{" "}
              <button
                onClick={() => openExternal(AUTHOR_URL)}
                className="hover:text-th-accent transition-colors"
              >
                @lullabyX
              </button>
            </p>
          </div>

          {/* Support + links */}
          <div className="border-t border-th-border-subtle px-5 py-3">
            <button
              onClick={() => openExternal(PATREON_URL)}
              className="w-full flex items-center justify-center gap-2 px-4 py-2 rounded-md bg-th-accent/10 text-th-accent hover:bg-th-accent/20 transition-colors text-[13px] font-medium"
            >
              <Heart size={14} />
              {t("about.support")}
            </button>
            <div className="mt-2.5 flex items-center justify-center gap-4 text-[12px]">
              <button
                onClick={() => openExternal(REPO_URL)}
                className="flex items-center gap-1.5 text-th-text-secondary hover:text-th-text-primary transition-colors"
              >
                <GithubMark size={14} />
                GitHub
              </button>
              <span className="text-th-text-muted/60">·</span>
              <button
                onClick={() => openExternal(ISSUES_URL)}
                className="flex items-center gap-1.5 text-th-text-secondary hover:text-th-text-primary transition-colors"
              >
                <CircleDot size={14} />
                {t("about.issues")}
              </button>
            </div>
          </div>

          {/* Credits + disclaimer */}
          <div className="border-t border-th-border-subtle px-5 py-3 space-y-1">
            <p className="pb-1 text-[11px] text-th-text-muted text-center">
              <Trans
                t={t}
                i18nKey="about.presets"
                components={{
                  autoeq: <SourceLink href={AUTOEQ} />,
                  oratory: <SourceLink href={ORATORY} />,
                  opra: <SourceLink href={OPRA} />,
                  license: <SourceLink href={OPRA_LICENSE} />,
                  nowrap: <span className="whitespace-nowrap" />,
                }}
              />
            </p>
            <p className="text-[10px] text-th-text-muted/70 text-center">
              {t("about.disclaimer")}
            </p>
            <p className="text-[10px] text-th-text-muted/70 text-center">
              {t("about.trademarks")}
            </p>
          </div>
        </div>
      </div>
      <div className="flex-1 min-h-[90px]" />
    </div>
  );
}
