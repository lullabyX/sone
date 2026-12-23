import { useCallback, useLayoutEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { focusElement, focusFirstIn } from "../../lib/spatialNav";
import TvKeyboard from "./TvKeyboard";
import { TvButton } from "./TvParts";

export interface TvPromptRequest {
  title: string;
  /** Text to start from (a name being changed). */
  initial?: string;
  /** Label of the confirming button. */
  confirm: string;
  /** Shown while the field is empty; "Name" by default. */
  placeholder?: string;
  /** Empty text can be submitted. */
  allowEmpty?: boolean;
  /** `false` submits the text as typed, without trimming. */
  trim?: boolean;
  /** Masks the text (a password). */
  secret?: boolean;
  /** Longest text the field and the on-screen keyboard accept. */
  maxLength?: number;
  /** Text with line breaks (a description): Enter adds a line, it does
   *  not submit. */
  multiline?: boolean;
}

/**
 * Asks for a line of text (a playlist name), or several lines (a
 * description), with the on-screen keyboard;
 * a physical keyboard types into the field too. Back cancels.
 */
export default function TvPrompt({
  request,
  onDone,
}: {
  request: TvPromptRequest;
  onDone: (text: string | null) => void;
}) {
  const { t } = useTranslation(["tv", "common"]);
  const [text, setText] = useState(request.initial ?? "");
  const panelRef = useRef<HTMLDivElement>(null);
  const { maxLength } = request;

  // Take focus on open, give it back on close.
  useLayoutEffect(() => {
    const previous = document.activeElement;
    if (panelRef.current) focusFirstIn(panelRef.current);
    return () => {
      if (previous instanceof HTMLElement && previous.isConnected) {
        focusElement(previous);
      }
    };
  }, []);

  const edit = useCallback(
    (change: (text: string) => string) =>
      setText((prev) => {
        const next = change(prev);
        return maxLength !== undefined &&
          next.length > maxLength &&
          next.length > prev.length
          ? prev
          : next;
      }),
    [maxLength],
  );

  const value = request.trim === false ? text : text.trim();
  const submit = () => {
    if (value || request.allowEmpty) onDone(value);
  };

  return (
    <div className="fixed inset-0 z-[10000] tv-overlay flex items-center justify-center bg-black/60">
      <div
        ref={panelRef}
        data-tv-modal
        data-tv-prompt
        role="dialog"
        aria-label={request.title}
        className="w-[32rem] max-w-[90vw] rounded-[1rem] bg-th-elevated p-[2rem] shadow-2xl"
      >
        <h2 className="text-[1.4rem] font-extrabold text-th-text-primary">
          {request.title}
        </h2>
        <label
          className={`tv-input mt-[1rem] flex rounded-[0.6rem] bg-th-surface px-[1rem] ${
            request.multiline ? "py-[0.6rem]" : "h-[2.8rem] items-center"
          }`}
        >
          {request.multiline ? (
            <textarea
              data-tv-focusable
              rows={4}
              maxLength={maxLength}
              value={text}
              onChange={(e) => setText(e.target.value)}
              spellCheck={false}
              placeholder={request.placeholder ?? t("prompt.name")}
              className="min-w-0 flex-1 resize-none bg-transparent text-[0.95rem] text-th-text-primary outline-none placeholder:text-th-text-faint"
            />
          ) : (
            <input
              data-tv-focusable
              type={request.secret ? "password" : "text"}
              maxLength={maxLength}
              value={text}
              onChange={(e) => setText(e.target.value)}
              onKeyDown={(e) => {
                // Enter that commits an input method's text is not a submit.
                if (e.nativeEvent.isComposing || e.keyCode === 229) return;
                if (e.key !== "Enter") return;
                // Focus returns to the opener: its keypress must not reopen it.
                e.preventDefault();
                submit();
              }}
              spellCheck={false}
              placeholder={request.placeholder ?? t("prompt.name")}
              className="min-w-0 flex-1 bg-transparent text-[0.95rem] text-th-text-primary outline-none placeholder:text-th-text-faint"
            />
          )}
        </label>
        <div className="mt-[1rem]">
          <TvKeyboard autoFocus onChange={edit} empty={text === ""} />
        </div>
        <div className="mt-[1.4rem] flex gap-[0.8rem]">
          <TvButton primary label={request.confirm} onClick={submit} />
          <TvButton label={t("common:cancel")} onClick={() => onDone(null)} />
        </div>
      </div>
    </div>
  );
}
