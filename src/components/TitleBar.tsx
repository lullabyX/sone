import { useEffect, useState, useCallback } from "react";
import { useTranslation } from "react-i18next";
import { Minus, X, Square, Copy, Minimize2 } from "lucide-react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useWindowFullscreen } from "../hooks/useWindowFullscreen";

export const TITLEBAR_HEIGHT = 32;

function useWindowControls() {
  const [isMaximized, setIsMaximized] = useState(false);
  const [isFocused, setIsFocused] = useState(true);
  const isFullscreen = useWindowFullscreen();

  useEffect(() => {
    const win = getCurrentWindow();

    win
      .isMaximized()
      .then(setIsMaximized)
      .catch(() => {});
    win
      .isFocused()
      .then(setIsFocused)
      .catch(() => {});

    const unlistenResize = win.onResized(() => {
      win
        .isMaximized()
        .then(setIsMaximized)
        .catch(() => {});
    });
    const unlistenFocus = win.onFocusChanged(({ payload }) => {
      setIsFocused(payload);
    });

    return () => {
      unlistenResize.then((fn) => fn()).catch(() => {});
      unlistenFocus.then((fn) => fn()).catch(() => {});
    };
  }, []);

  // Window managers ignore minimize and maximize on a fullscreen window, so
  // the buttons leave fullscreen first.
  const minimize = useCallback(async () => {
    const win = getCurrentWindow();
    try {
      if (isFullscreen) await win.setFullscreen(false);
      await win.minimize();
    } catch {
      /* ignore */
    }
  }, [isFullscreen]);

  // Explicit branch dodges wry#622 — toggleMaximize is flaky on frameless windows
  const toggleMaximize = useCallback(async () => {
    const win = getCurrentWindow();
    try {
      if (isFullscreen) {
        await win.setFullscreen(false);
      } else if (await win.isMaximized()) {
        await win.unmaximize();
      } else {
        await win.maximize();
      }
    } catch {
      /* ignore */
    }
  }, [isFullscreen]);

  const close = useCallback(() => {
    getCurrentWindow()
      .close()
      .catch(() => {});
  }, []);

  return {
    isMaximized,
    isFullscreen,
    isFocused,
    minimize,
    toggleMaximize,
    close,
  };
}

export default function TitleBar() {
  const { t } = useTranslation(["browse", "common"]);
  const {
    isMaximized,
    isFullscreen,
    isFocused,
    minimize,
    toggleMaximize,
    close,
  } = useWindowControls();

  // Double-click maximize is handled by Tauri's drag-region script
  return (
    <div
      data-tauri-drag-region
      className="flex items-center justify-between bg-th-surface border-b border-th-border-subtle select-none shrink-0"
      style={{ height: TITLEBAR_HEIGHT }}
    >
      {/* Left zone: app icon + wordmark + accent indicator (also draggable) */}
      <div
        data-tauri-drag-region
        className="flex items-center gap-2 pl-3 pr-4 h-full"
      >
        <img
          src="/sone-icon.png"
          alt=""
          width={16}
          height={16}
          draggable={false}
          className={`pointer-events-none transition-opacity ${
            isFocused ? "opacity-100" : "opacity-50"
          }`}
        />
        <span
          className={`pointer-events-none text-[11px] font-semibold tracking-wider text-th-text-primary transition-opacity ${
            isFocused ? "opacity-100" : "opacity-50"
          }`}
        >
          SONE
        </span>
        <span
          className={`w-1.5 h-1.5 rounded-full bg-th-accent shrink-0 pointer-events-none transition-opacity ${
            isFocused ? "opacity-100" : "opacity-50"
          }`}
        />
      </div>

      {/* Middle zone (flex grows to fill — draggable) */}
      <div data-tauri-drag-region className="flex-1 h-full" />

      {/* Right zone: window controls */}
      <div
        className={`flex items-center gap-1 pr-2 h-full transition-opacity ${
          isFocused ? "opacity-100" : "opacity-60"
        }`}
      >
        <button
          onClick={minimize}
          aria-label={t("window.minimize")}
          className="w-7 h-7 rounded-full flex items-center justify-center text-th-text-muted hover:bg-th-button-hover hover:text-th-text-primary transition-colors"
        >
          <Minus size={14} />
        </button>
        <button
          onClick={toggleMaximize}
          aria-label={
            isFullscreen
              ? t("window.exitFullScreen")
              : isMaximized
                ? t("window.restore")
                : t("window.maximize")
          }
          className="w-7 h-7 rounded-full flex items-center justify-center text-th-text-muted hover:bg-th-button-hover hover:text-th-text-primary transition-colors"
        >
          {isFullscreen ? (
            <Minimize2 size={12} />
          ) : isMaximized ? (
            <Copy size={12} />
          ) : (
            <Square size={12} />
          )}
        </button>
        <button
          onClick={close}
          aria-label={t("common:close")}
          className="w-7 h-7 rounded-full flex items-center justify-center text-th-text-muted hover:bg-red-500/80 hover:text-white transition-colors"
        >
          <X size={14} />
        </button>
      </div>
    </div>
  );
}
