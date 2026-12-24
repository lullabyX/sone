import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type ReactNode,
  type RefObject,
} from "react";
import { useTranslation } from "react-i18next";
import { useAtom, useSetAtom } from "jotai";
import { eqGetState, type OutputView } from "../../api/equalizer";
import { eqWindowAtom, receiveEqStateAtom } from "../../atoms/equalizer";
import { useEqualizer } from "../../hooks/useEqualizer";
import { useEscapeDismiss } from "../../hooks/useEscapeDismiss";
import { usePlaybackActions } from "../../hooks/usePlaybackActions";
import { DISMISS_PRIORITY, onLayerOpen } from "../../lib/dismissStack";
import {
  clickWithoutFocus,
  isFocusByKeyboard,
  keepSpaceOnButtons,
} from "./focus";
import MainView, { Heading, type EqView } from "./MainView";

/** A click there leaves the panel open. It is part of the player bar itself. */
const STAYS_OPEN = ".player-bar, .sone-toasts, [data-menu-portal]";

/** The output is usually known before that, so nothing flashes. */
const WAIT_FOR_OUTPUT_MS = 300;

/** What can be opened from the main view. Its controls show only for these. */
const READY: readonly (EqView | "editor")[] = [];

interface EqPanelProps {
  /** Gets the focus back. */
  buttonRef: RefObject<HTMLButtonElement | null>;
}

export default function EqPanel({ buttonRef }: EqPanelProps) {
  const [eqWindow, setEqWindow] = useAtom(eqWindowAtom);
  const close = useCallback(() => setEqWindow("closed"), [setEqWindow]);
  // TV mode has no player bar, and the panel shouldn't be open after it.
  useEffect(() => close, [close]);
  return eqWindow === "panel" ? (
    <OpenPanel buttonRef={buttonRef} onClose={close} />
  ) : null;
}

/** Asks for the state now and whenever the window gets the focus: a paused
 *  SONE isn't told when it is moved to another output. */
function useFreshState() {
  const receive = useSetAtom(receiveEqStateAtom);
  useEffect(() => {
    const ask = () =>
      void eqGetState(true)
        .then(receive)
        .catch(() => {});
    ask();
    window.addEventListener("focus", ask);
    return () => window.removeEventListener("focus", ask);
  }, [receive]);
}

function useHasWaited(ms: number): boolean {
  const [hasWaited, setHasWaited] = useState(false);
  useEffect(() => {
    const timer = setTimeout(() => setHasWaited(true), ms);
    return () => clearTimeout(timer);
  }, [ms]);
  return hasWaited;
}

function OpenPanel({
  buttonRef,
  onClose,
}: EqPanelProps & { onClose: () => void }) {
  const { t } = useTranslation(["player", "errors"]);
  const { state } = useEqualizer();
  const setEqWindow = useSetAtom(eqWindowAtom);
  const panelRef = useRef<HTMLDivElement>(null);
  const hasFocusRef = useRef(false);
  const hasWaited = useHasWaited(WAIT_FOR_OUTPUT_MS);
  const [{ view }, setOpened] = useState<{
    view: EqView;
    /** The output a view other than "main" was opened for. */
    viewOutput: OutputView | null;
  }>({ view: "main", viewOutput: null });
  useFreshState();

  useEscapeDismiss(
    true,
    () => {
      if (view !== "main") return setOpened({ view: "main", viewOutput: null });
      if (
        isFocusByKeyboard() &&
        panelRef.current?.contains(document.activeElement)
      )
        buttonRef.current?.focus();
      onClose();
    },
    DISMISS_PRIORITY.equalizer,
  );

  useEffect(() => {
    const onMouseDown = (e: MouseEvent) => {
      if (!(e.target as Element).closest(STAYS_OPEN)) onClose();
    };
    document.addEventListener("mousedown", onMouseDown);
    const off = onLayerOpen((priority) => {
      // Dialogs opened from a menu are just above it.
      if (
        priority >= DISMISS_PRIORITY.overlay &&
        priority !== DISMISS_PRIORITY.contextMenu
      )
        onClose();
    });
    return () => {
      document.removeEventListener("mousedown", onMouseDown);
      off();
    };
  }, [onClose]);

  const isBitPerfect = state?.status === "bitPerfect";
  const isKnown = !!state && state.current.key !== "";
  const isShown = isBitPerfect || isKnown || hasWaited || !!state?.current.name;

  // A mouse click never focuses the button, so it was the keyboard.
  useLayoutEffect(() => {
    if (!isShown || document.activeElement !== buttonRef.current) return;
    const panel = panelRef.current;
    (panel?.querySelector<HTMLElement>("button") ?? panel)?.focus();
  }, [isShown, buttonRef]);

  // What had the focus can go away with its state.
  useLayoutEffect(() => {
    if (
      hasFocusRef.current &&
      document.activeElement === document.body &&
      isFocusByKeyboard()
    )
      panelRef.current?.focus({ preventScroll: true });
  });

  if (!isShown) return null;

  const opener = (to: Exclude<EqView, "main"> | "editor") => {
    if (!READY.includes(to) || !isKnown) return undefined;
    return () => {
      if (to === "editor") setEqWindow("editor");
      else setOpened({ view: to, viewOutput: state.current });
    };
  };

  return (
    <div
      ref={panelRef}
      role="dialog"
      aria-label={t("equalizer.title")}
      tabIndex={-1}
      onMouseDown={clickWithoutFocus}
      onKeyDown={keepSpaceOnButtons}
      onFocus={() => {
        hasFocusRef.current = true;
      }}
      onBlur={() => {
        hasFocusRef.current = false;
      }}
      // The 40px keep the window's own buttons free.
      className="fixed right-4 bottom-[98px] w-[400px] max-w-[calc(100%-32px)] max-h-[calc(100%-98px-40px)] overflow-x-hidden overflow-y-auto custom-scrollbar flex flex-col gap-3 p-4 bg-th-surface rounded-xl border border-th-border-popover shadow-2xl shadow-black/60 outline-none cursor-default animate-fadeIn"
    >
      {isBitPerfect ? (
        <BitPerfectNotice heading={<Heading output={state.current} />} />
      ) : !isKnown ? (
        <>
          <Heading />
          <p className="py-4 text-center text-balance text-[13px] text-th-text-muted">
            {state?.current.name
              ? t("equalizer.notRecognized")
              : t("errors:equalizer.noOutput")}
          </p>
        </>
      ) : (
        view === "main" && <MainView state={state} opener={opener} />
      )}
    </div>
  );
}

function BitPerfectNotice({ heading }: { heading: ReactNode }) {
  const { t } = useTranslation("player");
  const { setBitPerfect } = usePlaybackActions();
  return (
    <>
      {heading}
      <div className="flex flex-col items-center gap-1 px-2 py-4 text-center">
        <p className="text-[14px] font-semibold text-th-text-primary">
          {t("equalizer.bitPerfect.title")}
        </p>
        <p className="text-[12px] text-th-text-muted">
          {t("equalizer.bitPerfect.reason")}
        </p>
        <button
          type="button"
          onClick={() => void setBitPerfect(false)}
          className="mt-3 h-9 px-4 rounded-lg text-[13px] font-medium bg-th-button text-th-text-primary hover:bg-th-button-hover transition-colors duration-150"
        >
          {t("equalizer.bitPerfect.turnOff")}
        </button>
      </div>
    </>
  );
}
