import i18n from "../i18n";
import { formatNumber } from "./localeFormat";

// Helpers for safely working with SoneError values that arrive over Tauri IPC.
//
// SoneError is serialized as { kind: "Api" | "Parse" | ..., message: string | object }.
// For SoneError::Api `message` is { status, body }, for SoneError::ProxyBlocked it is
// { reason } and for SoneError::User it is { code, detail } — passing any of them to
// setError(string) and rendering it crashes React with "Objects are not valid as a React
// child" and unmounts the tree. Always go through one of the accessors below; never read
// `err.message` directly.

// `message` is deliberately `unknown`: its shape depends on the variant
// (`{ status, body }` for Api, `{ reason }` for ProxyBlocked, `{ code, detail }`
// for User, a bare string for most others), and typing it as a union only
// invites reading the wrong field off the wrong variant. Every accessor below
// narrows before it reads.
interface SoneErrorShape {
  kind: string;
  message: unknown;
}

function isSoneError(err: unknown): err is SoneErrorShape {
  return (
    typeof err === "object" &&
    err !== null &&
    "kind" in err &&
    "message" in err &&
    typeof (err as { kind: unknown }).kind === "string"
  );
}

function parseIfJson(err: unknown): unknown {
  if (typeof err !== "string") return err;
  try {
    return JSON.parse(err) as unknown;
  } catch {
    return null;
  }
}

/** True for SoneError::User: our own sentence, sent as a code to translate. */
export function isUserError(err: unknown): boolean {
  const parsed = parseIfJson(err);
  return isSoneError(parsed) && parsed.kind === "User";
}

/** The code of a SoneError::User, or null for any other error. */
export function userErrorCode(err: unknown): string | null {
  const parsed = parseIfJson(err);
  if (!isSoneError(parsed) || parsed.kind !== "User") return null;
  const code = (parsed.message as { code?: unknown } | null)?.code;
  return typeof code === "string" ? code : null;
}

/** The text for a SoneError::User, `fallback` if its code is unknown, or null
 *  for any other error. */
function userErrorMessage(err: unknown, fallback: string): string | null {
  const parsed = parseIfJson(err);
  if (!isSoneError(parsed) || parsed.kind !== "User") return null;
  const { code, detail } = (parsed.message ?? {}) as {
    code?: unknown;
    detail?: unknown;
  };
  if (typeof code !== "string") return fallback;
  const key = `errors:backend.${code}`;
  // Without `returnObjects: false` a group such as "overlay" counts as a key.
  if (!i18n.exists(key, { returnObjects: false })) return fallback;
  const text = typeof detail === "string" ? detail : "";
  return i18n.t(key as "errors:unexpected", {
    // In kHz, with a decimal point.
    detail:
      code === "audio.rateUnsupported" && text
        ? formatNumber(Number(text))
        : text,
  });
}

/** The text for a SoneError::Network: its technical detail in English after
 *  words of our own, `fallback` without a detail, or null for any other error. */
function networkErrorMessage(err: unknown, fallback: string): string | null {
  const parsed = parseIfJson(err);
  if (!isSoneError(parsed) || parsed.kind !== "Network") return null;
  const detail = parsed.message;
  return typeof detail === "string" && detail
    ? i18n.t("errors:backend.proxy.testFailed", { detail })
    : fallback;
}

/**
 * The reason a request was refused before it left the process, or null.
 *
 * `SoneError` is `#[serde(tag = "kind", content = "message")]`, so
 * `ProxyBlocked { reason }` arrives as `{ kind: "ProxyBlocked", message: { reason } }`
 * — `message` is an OBJECT, exactly like `Api`'s. Interpolating it into a
 * string renders "[object Object]" and handing it to a React child unmounts
 * the tree; this repo has shipped a blank screen from that once already. So the
 * shape is checked rather than assumed, and anything unexpected returns null
 * instead of a stringified object.
 *
 * A blocked proxy is never a property of the thing being fetched: the same
 * refusal applies to every request, so callers must stop rather than advance.
 */
export function getProxyBlockedReason(err: unknown): string | null {
  const parsed = parseIfJson(err);
  if (!isSoneError(parsed)) return null;
  if (parsed.kind !== "ProxyBlocked") return null;
  const msg = parsed.message as { reason?: unknown };
  if (
    typeof msg === "object" &&
    msg !== null &&
    typeof msg.reason === "string"
  ) {
    const reason = msg.reason.trim();
    if (reason.length > 0) return reason;
  }
  // The kind is right but the payload is not what the backend promises. Still a
  // block — saying so with a generic reason beats reporting no block at all.
  return i18n.t("errors:proxyRefused");
}

/** Check if an error is a network error (SoneError::Network). */
export function isNetworkError(error: unknown): boolean {
  try {
    const parsed = typeof error === "string" ? JSON.parse(error) : error;
    return parsed?.kind === "Network";
  } catch {
    return false;
  }
}

/** Check if a play was refused because a newer one or a stop came before it could start. */
export function isSupersededError(error: unknown): boolean {
  return (error as { kind?: unknown } | null)?.kind === "Superseded";
}

export function getApiStatus(err: unknown): number | null {
  if (!isSoneError(err)) return null;
  if (err.kind !== "Api") return null;
  const msg = err.message as { status?: unknown };
  if (
    typeof msg === "object" &&
    msg !== null &&
    typeof msg.status === "number"
  ) {
    return msg.status;
  }
  return null;
}

// JSON:API error bodies look like { errors: [{ detail, title, ... }] }. Surface
// the human-readable detail(s) instead of the raw JSON envelope.
function apiBodyDetail(status: unknown, body: string): string {
  try {
    const parsed = JSON.parse(body) as {
      errors?: Array<{ detail?: string; title?: string }>;
    };
    const wait = (parsed as { retryAfterSecs?: unknown })?.retryAfterSecs;
    if (status === 429 && typeof wait === "number") {
      return i18n.t("errors:rateLimited", { seconds: wait });
    }
    const direct = (parsed as { userMessage?: unknown })?.userMessage;
    if (typeof direct === "string" && direct.length > 0) return direct;
    if (parsed && Array.isArray(parsed.errors)) {
      const details = parsed.errors
        .map((e) => e.detail || e.title)
        .filter((d): d is string => typeof d === "string" && d.length > 0);
      if (details.length > 0) return details.join("\n");
    }
  } catch {
    // not JSON — fall through to the raw body
  }
  return body;
}

export function safeErrorMessage(err: unknown, fallback: string): string {
  const blocked = getProxyBlockedReason(err);
  if (blocked) return blocked;
  const ownText =
    userErrorMessage(err, fallback) ?? networkErrorMessage(err, fallback);
  if (ownText !== null) return ownText;
  if (typeof err === "string") return err;
  if (isSoneError(err)) {
    const msg = err.message as { status?: unknown; body?: unknown };
    if (typeof msg === "string") return msg;
    if (
      typeof msg === "object" &&
      msg !== null &&
      typeof msg.body === "string"
    ) {
      return apiBodyDetail(msg.status, msg.body) || fallback;
    }
    return fallback;
  }
  if (err instanceof Error && typeof err.message === "string")
    return err.message;
  return fallback;
}

export function formatSoneError(err: unknown): string {
  const parsed = parseIfJson(err);
  const unexpected = i18n.t("errors:unexpected");

  const blocked = getProxyBlockedReason(parsed);
  if (blocked) return blocked;
  const ownText =
    userErrorMessage(parsed, unexpected) ??
    networkErrorMessage(parsed, unexpected);
  if (ownText !== null) return ownText;

  const msg = (parsed as { message?: unknown })?.message;

  if (typeof msg === "string") return msg;
  if (msg && typeof msg === "object") {
    const { status, body } = msg as { status?: unknown; body?: unknown };
    return typeof body === "string"
      ? apiBodyDetail(status, body)
      : (JSON.stringify(body) ?? unexpected);
  }
  return typeof err === "string" ? err : unexpected;
}
