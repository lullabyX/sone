import {
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type KeyboardEvent,
  type MouseEvent,
} from "react";
import {
  formatField,
  LIMITS,
  readField,
  stepField,
  type Field,
  type FieldProblem,
} from "./bandFields";
import { isFocusByKeyboard } from "./focus";

/** Someone who types "1000" doesn't want to hear 1, 10 and 100 on the way. */
const TYPING_PAUSE_MS = 600;

interface NumberFieldProps {
  field: Field;
  value: number;
  label: string;
  disabled: boolean;
  /** The element that says what is wrong. */
  describedBy: string;
  onChange: (value: number) => void;
  onProblem: (problem: FieldProblem | null) => void;
}

/** A number that can be typed or stepped. What can't be used is marked, and
 *  goes when the field is left. */
export default function NumberField(props: NumberFieldProps) {
  const { field, value, label, disabled, describedBy } = props;
  const inputRef = useRef<HTMLInputElement>(null);
  /** What is typed, until it is confirmed. */
  const [text, setText] = useState<string | null>(null);
  const [isWrong, setIsWrong] = useState(false);
  /** The same, but without waiting for a render. */
  const hasProblemRef = useRef(false);
  const latest = useRef({ props, text });
  useLayoutEffect(() => {
    latest.current = { props, text };
  });
  /** What Escape goes back to. */
  const startRef = useRef(value);
  const timerRef = useRef<ReturnType<typeof setTimeout>>(undefined);

  const mark = (problem: FieldProblem | null) => {
    if (problem || hasProblemRef.current) props.onProblem(problem);
    hasProblemRef.current = problem !== null;
    setIsWrong(problem !== null);
  };
  const forget = () => {
    clearTimeout(timerRef.current);
    setText(null);
    mark(null);
  };
  /** Uses what is typed. False if it can't be used. */
  const take = (): boolean => {
    clearTimeout(timerRef.current);
    const { props, text } = latest.current;
    if (text === null || text === formatField(field, props.value)) return true;
    const read = readField(field, text);
    if (typeof read === "string") {
      mark(read);
      return false;
    }
    if (read !== props.value) props.onChange(read);
    return true;
  };
  // A window that closes doesn't blur its fields first.
  useEffect(
    () => () => {
      const { props, text } = latest.current;
      const read = text === null ? "notNumber" : readField(props.field, text);
      clearTimeout(timerRef.current);
      if (hasProblemRef.current) props.onProblem(null);
      if (typeof read === "number" && read !== props.value)
        props.onChange(read);
    },
    [],
  );

  const onKeyDown = (e: KeyboardEvent) => {
    if (e.ctrlKey || e.altKey || e.metaKey) return;
    if (e.key === "Enter") {
      e.preventDefault();
      if (!take()) return;
      const read = text === null ? value : readField(field, text);
      if (typeof read === "number") startRef.current = read;
      forget();
      inputRef.current?.select();
    } else if (e.key === "Escape") {
      const isTyped = text !== null && text !== formatField(field, value);
      if (!isTyped && value === startRef.current) return;
      e.preventDefault();
      e.stopPropagation();
      forget();
      if (value !== startRef.current) props.onChange(startRef.current);
    } else if (e.key === "ArrowUp" || e.key === "ArrowDown") {
      e.preventDefault();
      const typed = text === null ? value : readField(field, text);
      const from = typeof typed === "number" ? typed : value;
      const next = stepField(
        field,
        from,
        e.key === "ArrowUp" ? 1 : -1,
        e.shiftKey,
      );
      forget();
      if (next !== value) props.onChange(next);
    }
  };

  // The first click selects the whole number, the next one sets the cursor.
  const onMouseDown = (e: MouseEvent<HTMLInputElement>) => {
    if (disabled || e.button !== 0 || document.activeElement === e.target)
      return;
    e.preventDefault();
    e.currentTarget.focus();
    e.currentTarget.select();
  };

  const [min, max] = LIMITS[field];
  return (
    <input
      ref={inputRef}
      type="text"
      inputMode="decimal"
      role="spinbutton"
      data-field={field}
      aria-label={label}
      aria-valuemin={min}
      aria-valuemax={max}
      aria-valuenow={value}
      aria-valuetext={formatField(field, value)}
      aria-invalid={isWrong}
      aria-describedby={isWrong ? describedBy : undefined}
      autoComplete="off"
      spellCheck={false}
      disabled={disabled}
      value={text ?? formatField(field, value)}
      onChange={(e) => {
        const typed = e.target.value;
        setText(typed);
        if (typeof readField(field, typed) === "number") mark(null);
        clearTimeout(timerRef.current);
        timerRef.current = setTimeout(take, TYPING_PAUSE_MS);
      }}
      onFocus={(e) => {
        startRef.current = value;
        if (isFocusByKeyboard()) e.target.select();
      }}
      onBlur={() => {
        take();
        forget();
      }}
      onKeyDown={onKeyDown}
      onMouseDown={onMouseDown}
      className={`w-full min-w-0 h-[30px] px-2 rounded-md bg-th-inset border text-[13px] tabular-nums text-th-text-primary outline-none disabled:text-th-text-disabled ${
        isWrong
          ? "border-th-error"
          : "border-th-border-subtle focus:border-th-accent"
      }`}
    />
  );
}
