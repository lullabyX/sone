import { afterEach, describe, expect, it } from "vitest";
import i18n, { loadLanguage } from "../i18n";
import {
  formatSoneError,
  getProxyBlockedReason,
  isUserError,
  safeErrorMessage,
} from "./errorUtils";
import { setFormatLocale } from "./localeFormat";

const user = (code: unknown, detail: unknown = null) => ({
  kind: "User",
  message: { code, detail },
});
const rateLimited = (body: object) => ({
  kind: "Api",
  message: { status: 429, body: JSON.stringify(body) },
});
const UNEXPECTED = "An unexpected error occurred";

afterEach(() => {
  i18n.removeResourceBundle("de", "errors");
  setFormatLocale("en", []);
  return i18n.changeLanguage("en");
});

describe("coded backend errors", () => {
  it.each([
    ["overlay.hostEmpty", null, "Host cannot be empty"],
    ["overlay.hostInvalid", "foo", "Invalid host address: foo"],
    ["scrobble.notConfigured", "Last.fm", "Last.fm not configured"],
    [
      "update.notWritable",
      "/opt/a & <b>",
      "Can't update here: /opt/a & <b> isn't writable. Download the new version from the release page.",
    ],
  ])("shows the text of %s", (code, detail, text) => {
    expect(safeErrorMessage(user(code, detail), "x")).toBe(text);
    expect(formatSoneError(user(code, detail))).toBe(text);
    expect(formatSoneError(JSON.stringify(user(code, detail)))).toBe(text);
  });

  it("shows a sample rate with the language's decimal sign", async () => {
    const shown = (khz: string) =>
      safeErrorMessage(user("audio.rateUnsupported", khz), "x").replace(
        /\s/g,
        " ",
      );
    expect(shown("44.1")).toContain("44.1kHz");
    setFormatLocale("de", []);
    await loadLanguage("de");
    expect(shown("44.1")).toContain("44,1 kHz");
    expect(shown("22.05")).toContain("22,05 kHz");
    expect(shown("96")).toContain("96 kHz");
  });

  it("leaves detail that looks like a placeholder alone", () => {
    expect(
      safeErrorMessage(
        user("overlay.hostInvalid", "{{detail}} $t(common:x)"),
        "x",
      ),
    ).toBe("Invalid host address: {{detail}} $t(common:x)");
  });

  it.each([
    ["unknown", user("overlay.nope")],
    ["a group of codes", user("overlay")],
    ["empty", user("")],
    ["not a string", user({ a: 1 })],
    ["missing", { kind: "User", message: null }],
  ])("falls back when the code is %s", (_, err) => {
    expect(safeErrorMessage(err, "x")).toBe("x");
    expect(formatSoneError(err)).toBe(UNEXPECTED);
  });

  it("follows the app language when the message is read", async () => {
    i18n.addResourceBundle("de", "errors", {
      unexpected: "Unerwarteter Fehler",
      proxyRefused: "Vom Proxy abgelehnt",
      rateLimited: "Zu viele Anfragen, neuer Versuch in {{seconds}} s",
      backend: { overlay: { hostInvalid: "Ungültiger Host: {{detail}}" } },
    });
    await i18n.changeLanguage("de");
    expect(safeErrorMessage(user("overlay.hostInvalid", "foo"), "x")).toBe(
      "Ungültiger Host: foo",
    );
    expect(safeErrorMessage(user("overlay.hostEmpty"), "x")).toBe(
      "Host cannot be empty",
    );
    expect(
      safeErrorMessage(
        rateLimited({ retryAfterSecs: 7, userMessage: "english" }),
        "x",
      ),
    ).toBe("Zu viele Anfragen, neuer Versuch in 7 s");
    expect(getProxyBlockedReason({ kind: "ProxyBlocked", message: {} })).toBe(
      "Vom Proxy abgelehnt",
    );
    expect(formatSoneError(null)).toBe("Unerwarteter Fehler");
  });

  it("tells our own text from technical errors", () => {
    expect(isUserError(user("overlay.hostEmpty"))).toBe(true);
    expect(isUserError({ kind: "Audio", message: "x" })).toBe(false);
    expect(isUserError("x")).toBe(false);
    expect(isUserError(undefined)).toBe(false);
  });
});

describe("network errors", () => {
  const offline = { kind: "Network", message: "error sending request" };

  it.each([
    ["en", "Connection failed: error sending request"],
    ["de", "Verbindung fehlgeschlagen: error sending request"],
  ] as const)(
    "say what the technical detail is about (%s)",
    async (code, text) => {
      await loadLanguage(code);
      for (const err of [offline, JSON.stringify(offline)]) {
        expect(safeErrorMessage(err, "x")).toBe(text);
        expect(formatSoneError(err)).toBe(text);
      }
    },
  );

  it("fall back without a detail", () => {
    for (const message of ["", null, { a: 1 }]) {
      expect(safeErrorMessage({ kind: "Network", message }, "x")).toBe("x");
      expect(formatSoneError({ kind: "Network", message })).toBe(UNEXPECTED);
    }
  });
});

describe("rate limiting", () => {
  it("keeps the backend's English wording", () => {
    const err = rateLimited({
      status: 429,
      retryAfterSecs: 1,
      userMessage: "ignored",
    });
    const text = "Too many requests — retrying in 1s";
    expect(safeErrorMessage(err, "x")).toBe(text);
    expect(formatSoneError(err)).toBe(text);
  });

  it("shows the server's own text when it gives no wait", () => {
    const err = rateLimited({ errors: [{ detail: "Slow down" }] });
    expect(safeErrorMessage(err, "x")).toBe("Slow down");
    expect(formatSoneError(err)).toBe("Slow down");
  });
});

it("never returns an object", () => {
  const messages = [
    undefined,
    null,
    "",
    "text",
    7,
    [],
    {},
    { reason: { a: 1 } },
    { reason: "" },
    { status: 500, body: "b" },
    { status: 429, body: "null" },
    { status: 429, body: '{"retryAfterSecs":{}}' },
    { status: 500, body: { a: 1 } },
    { status: 500 },
    { code: "overlay" },
    { code: "overlay.hostInvalid", detail: { a: 1 } },
    { code: { a: 1 }, detail: [] },
  ];
  const kinds = ["Api", "Network", "User", "ProxyBlocked", "Io", "New"];
  const errs: unknown[] = [undefined, null, "", "text", 7, {}, new Error("e")];
  for (const kind of kinds) {
    errs.push({ kind });
    for (const message of messages) errs.push({ kind, message });
  }
  for (const err of errs) {
    for (const e of [err, JSON.stringify(err)]) {
      for (const text of [safeErrorMessage(e, "x"), formatSoneError(e)]) {
        expect(typeof text, JSON.stringify(e)).toBe("string");
        expect(text).not.toContain("[object");
        expect(text).not.toContain("returned an object");
      }
    }
  }
});
