import { ESLint } from "eslint";
import { describe, expect, it } from "vitest";

const eslint = new ESLint({ overrideConfigFile: "eslint.i18n.config.js" });

async function findings(code, filePath = "src/probe.tsx") {
  const [result] = await eslint.lintText(code, { filePath });
  const fatal = result.messages.find((m) => m.fatal);
  if (fatal) throw new Error(`${fatal.message} in: ${code}`);
  return result.messages.filter((m) => m.ruleId);
}

const jsx = (body) => `const view = (on, n, name, t) => ${body};`;

const REPORTED = {
  "plain text": jsx("<p>Hello there</p>"),
  "one capitalized word": jsx("<p>TRACKS</p>"),
  "a string child": jsx('<p>{"added"}</p>'),
  "a conditional": jsx('<p>{on ? <b /> : "added"}</p>'),
  "a nested conditional": jsx('<p>{on ? n : n ? name : "added"}</p>'),
  "a logical fallback": jsx('<p>{name ?? "added"}</p>'),
  "a template": jsx("<p>{`${n} added`}</p>"),
  "a concatenation": jsx('<p>{"added " + n}</p>'),
  "a plural ending": jsx('<p>{n === 1 ? "" : "s"}</p>'),
  "text inside Trans": jsx('<Trans i18nKey="browse:x">Hello</Trans>'),
  "text in a constant": "const EMPTY = <p>Hello there</p>;",
  "a title": jsx('<b title="added" />'),
  "a title on a link": jsx('<a title="added" />'),
  "an aria-label": jsx('<b aria-label={on ? "added" : name} />'),
  "a placeholder": jsx('<input placeholder="added" />'),
  "an alt": jsx('<img alt="added" />'),
  "a label field": 'const tabs = [{ label: "added" }];',
  "a primary field": 'const node = { primary: "stream" };',
  "a secondary field": 'const node = { secondary: "stream" };',
  "an eyebrow field": 'const node = { eyebrow: "stream" };',
  "a heading field": 'const node = { heading: "stream" };',
  "a hint field": 'const node = { hint: "stream" };',
  "a header field": 'const node = { header: "stream" };',
  "a quoted field": 'const node = { "label": "stream" };',
  "a quoted aria-label": 'const props = { "aria-label": "close" };',
  "a label table": 'const LABELS = { all: "added" };',
  "a toast": 'showToast("added");',
  "a conditional toast": 'showToast(on ? name : "added");',
  "a toast action": 'showToast(name, "info", 1, { label: "undo" });',
  "an error setter": 'setError("failed");',
  "an error fallback": 'safeErrorMessage(err, "failed");',
  "a default translation": 't("browse:x", "Hello there");',
  "a thrown message": 'throw new Error("Not signed in");',
  "a name in English": 'const title = pick("Loved Tracks");',
  "a rejected message": 'Promise.reject(new Error("Couldn\'t load this"));',
  "a lookup by label": "dialog.querySelector(\"button[title='Quality']\");",
  "a lookup in a data attribute": jsx(
    "<b data-tv-fallback={'[aria-label=\"Show cover\"]'} />",
  ),
};

const REPORTED_ANYWHERE = [
  "Playlist",
  "Unknown error",
  "Bit-perfect",
  "Bit-depth reduced",
  "Sign-in failed",
  "Play/Pause",
  "Play / Pause",
  "ReplayGain applied · 3 dB",
  "DAC refused the format",
  "ALSA direct",
  "OS mixer",
  "TV mode",
  "1 track",
  "1 song",
  "couldn't load",
  "sign-in failed",
  "on/off switch",
  "TIDAL via SONE",
  "SONE is up to date",
  " songs",
  '" to queue',
];

const PASSED = {
  "translated text": jsx('<p title={t("browse:x")}>{t("browse:y", { n })}</p>'),
  "a conditional key": 'showToast(i18n.t(on ? "saved" : "removed"), "info");',
  "a table of keys": 'const tabs = [{ id: "home", label: "browse:home.tab" }];',
  "Trans without children": jsx('<Trans i18nKey="browse:x" />'),
  "Trans with components": jsx(
    '<Trans i18nKey="browse:x" components={{ b: <b className="font-bold" /> }} />',
  ),
  "code attributes": jsx(
    '<b id="Main" role="button" data-kind="Big Box" className={on ? "flex gap-2" : "truncate"} />',
  ),
  "styles and handlers": jsx(
    '<b style={{ transition: "opacity 1s ease" }} onClick={() => go("home")} />',
  ),
  "an icon": jsx(
    '<p>{on && <svg viewBox="0 0 24 24" fill="none"><path d="M1 1h2" /></svg>}</p>',
  ),
  urls: jsx('<a href="https://tidal.com">https://tidal.com</a>'),
  "names and symbols": jsx(
    "<p>SONE TIDAL Last.fm Libre.fm ListenBrainz Discord × • &nbsp;…</p>",
  ),
  "numbers and formats": jsx("<p>{n} / 3 · 24-bit / 96 kHz — FLAC</p>"),
  "a percentage": jsx("<p>{`${n}%`}</p>"),
  comparisons: 'const same = kind === "Music Video";',
  logs: 'console.warn("Failed to load it", err);',
  "a developer error":
    'throw new Error("useToast must be used within ToastProvider");',
  "a name saved in English":
    'const storedName = pick(name ? `${name} Radio` : "Loved Tracks");',
  "theme names": 'const PRESET_THEMES = [{ name: "Violet Night" }];',
};

const PASSED_ANYWHERE = [
  "playlist",
  "ALBUM_LIST",
  "ArrowLeft",
  "sone.volume.v1",
  "TIDAL User",
  "HI-RES LOSSLESS",
  "FLAC · 16-bit / 44.1 kHz",
  "absolute inset-0 w-full h-full object-cover",
  "text-th-text-primary font-black",
  "cursor-pointer group ",
  "group-hover:-mx-[2.5%] group-hover:-my-[1.8%]",
  "0 0 0 3px rgba(255,102,102,0.2)",
  "linear-gradient(to bottom, transparent 0%, black 50%)",
  "opacity 150ms ease-out",
  "(prefers-reduced-motion: reduce)",
  "[role='dialog'] video",
];

const literal = (text) => `const value = pick(${JSON.stringify(text)});`;

describe("untranslated text check", () => {
  it.each(Object.entries(REPORTED))("reports %s", async (_, code) => {
    expect(await findings(code)).toHaveLength(1);
  });

  it.each(REPORTED_ANYWHERE)("reports %j anywhere", async (text) => {
    expect(await findings(literal(text), "src/probe.ts")).toHaveLength(1);
  });

  it.each(Object.entries(PASSED))("passes %s", async (_, code) => {
    expect(await findings(code)).toEqual([]);
  });

  it.each(PASSED_ANYWHERE)("passes %j", async (text) => {
    expect(await findings(literal(text), "src/probe.ts")).toEqual([]);
  });
});
