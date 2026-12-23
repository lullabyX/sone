import { afterAll, describe, expect, it } from "vitest";
import i18n, { loadLanguage } from ".";
import {
  compactCount,
  formatPercent,
  setFormatLocale,
} from "../lib/localeFormat";
import { LANGUAGES, type LanguageCode } from "./languages";
import { SAME_AS_ENGLISH, SAME_EVERYWHERE } from "./sameAsEnglish";

type Texts = Record<string, string>;

const files = import.meta.glob<string>("./locales/*/*.json", {
  query: "?raw",
  import: "default",
  eager: true,
});

function flatten(value: object, prefix = ""): Texts {
  const texts: Texts = {};
  for (const [key, child] of Object.entries(value)) {
    if (typeof child === "object" && child !== null)
      Object.assign(texts, flatten(child as object, `${prefix}${key}.`));
    else texts[prefix + key] = String(child);
  }
  return texts;
}

/** Area ("common") → raw JSON. */
function rawFiles(code: string): Record<string, string> {
  const start = `./locales/${code}/`;
  return Object.fromEntries(
    Object.entries(files)
      .filter(([path]) => path.startsWith(start))
      .map(([path, raw]) => [path.slice(start.length, -".json".length), raw]),
  );
}

/** "area:key" → text. */
function textsOf(code: string): Texts {
  const texts: Texts = {};
  for (const [area, raw] of Object.entries(rawFiles(code)))
    Object.assign(texts, flatten(JSON.parse(raw) as object, `${area}:`));
  return texts;
}

const PLURAL = /_(zero|one|two|few|many|other)$/;
const baseOf = (key: string) => key.replace(PLURAL, "");
const isPlural = (key: string, english: Texts) =>
  PLURAL.test(key) && `${baseOf(key)}_other` in english;

/** The English text a translated key is compared with. */
function englishFor(key: string, english: Texts): string | undefined {
  if (!isPlural(key, english)) return english[key];
  return english[key.endsWith("_one") ? key : `${baseOf(key)}_other`];
}

function keyProblems(code: string, english: Texts, texts: Texts): string[] {
  const forms = new Intl.PluralRules(code).resolvedOptions().pluralCategories;
  const expected = new Set(
    Object.keys(english).flatMap((key) =>
      isPlural(key, english)
        ? forms.map((form) => `${baseOf(key)}_${form}`)
        : [key],
    ),
  );
  return [
    ...[...expected].filter((k) => !(k in texts)).map((k) => `${k}: missing`),
    ...Object.keys(texts)
      .filter((k) => !expected.has(k))
      .map((k) => `${k}: not needed`),
  ];
}

const NESTED = /\$t\([^)]*\)/g;
const PLACEHOLDER = /\{\{[^}]*\}\}/g;
const TAG = /<\/?[a-z]\w*\s*\/?>/gi;

/** Everything in a text that has to survive translation. */
function markup(text: string): string[] {
  const rest = text.replace(NESTED, "");
  return [
    ...(text.match(NESTED) ?? []),
    ...(rest.match(PLACEHOLDER) ?? []),
    ...(rest.match(TAG) ?? []),
  ].sort();
}

/** Only "{{count}}" may be left out, only of the form for exactly 1 ("Remove
 *  this song?"). French and Brazilian Portuguese use that form for 0 too. */
function mayOmitCount(code: string, key: string): boolean {
  return key.endsWith("_one") && new Intl.PluralRules(code).select(0) !== "one";
}

const withoutCount = (parts: string[]) =>
  parts.filter((part) => !/^\{\{count\b/.test(part));

function markupProblems(code: string, english: Texts, texts: Texts): string[] {
  return Object.entries(texts).flatMap(([key, text]) => {
    const source = englishFor(key, english);
    if (source === undefined) return [];
    const plural = isPlural(key, english);
    const wanted = markup(plural ? english[`${baseOf(key)}_other`] : source);
    const found = markup(text);
    const same = (a: string[], b: string[]) => a.join("\n") === b.join("\n");
    if (same(found, wanted)) return [];
    if (plural && mayOmitCount(code, key) && same(found, withoutCount(wanted)))
      return [];
    return [`${key}: has [${found.join(" ")}], needs [${wanted.join(" ")}]`];
  });
}

function spacingProblems(english: Texts, texts: Texts): string[] {
  return Object.entries(texts).flatMap(([key, text]) => {
    if (!text.trim()) return [`${key}: empty`];
    const source = englishFor(key, english) ?? "";
    return [
      ...(/^\s/.test(text) && !/^\s/.test(source)
        ? [`${key}: starts with a space`]
        : []),
      ...(/\s$/.test(text) && !/\s$/.test(source)
        ? [`${key}: ends with a space`]
        : []),
    ];
  });
}

const hasWords = (text: string) =>
  /\p{L}/u.test(
    text.replace(NESTED, "").replace(PLACEHOLDER, "").replace(TAG, ""),
  );

function untranslated(
  english: Texts,
  texts: Texts,
  allowed: readonly string[],
): string[] {
  return Object.entries(texts)
    .filter(
      ([key, text]) =>
        text === englishFor(key, english) &&
        hasWords(text) &&
        !allowed.includes(text),
    )
    .map(([key, text]) => `${key}: still English: "${text}"`);
}

const SPANISH_YOU = /(?<!\p{L})(tú|vos|tienes|tenés|puedes|podés)(?!\p{L})/iu;

function spanishYouProblems(texts: Texts): string[] {
  return Object.entries(texts).flatMap(([key, text]) => {
    const word = SPANISH_YOU.exec(text)?.[0];
    return word ? [`${key}: "${word}"`] : [];
  });
}

const english = textsOf("en");
const translated = LANGUAGES.map((l) => l.code).filter(
  (code): code is Exclude<LanguageCode, "en"> =>
    code !== "en" && Object.keys(rawFiles(code)).length > 0,
);

describe("English", () => {
  it("has both forms of every plural, with the same placeholders", () => {
    expect(keyProblems("en", english, english)).toEqual([]);
    expect(markupProblems("en", english, english)).toEqual([]);
    expect(spacingProblems(english, english)).toEqual([]);
  });

  it("is the only folder besides the listed languages", () => {
    const folders = new Set(Object.keys(files).map((p) => p.split("/")[2]));
    expect([...folders].sort()).toEqual(["en", ...translated].sort());
  });
});

describe.each(translated)("translation: %s", (code) => {
  it(`has the same files as English (${code})`, () => {
    expect(Object.keys(rawFiles(code)).sort()).toEqual(
      Object.keys(rawFiles("en")).sort(),
    );
  });

  it(`has the same keys, in every plural form (${code})`, () => {
    expect(keyProblems(code, english, textsOf(code))).toEqual([]);
  });

  it(`keeps placeholders, tags and references (${code})`, () => {
    expect(markupProblems(code, english, textsOf(code))).toEqual([]);
  });

  it(`has no empty text or stray spaces (${code})`, () => {
    expect(spacingProblems(english, textsOf(code))).toEqual([]);
  });

  it(`spaces percent signs like formatPercent (${code})`, () => {
    setFormatLocale(code, []);
    const space = /\s/.test(formatPercent(7)) ? " " : "";
    setFormatLocale("en", []);
    const signs = Object.values(textsOf(code)).flatMap((text) =>
      [...text.matchAll(/(?:\}\}|\d)(\s*)%/g)].map((m) => m[1]),
    );
    expect(signs.length).toBeGreaterThan(0);
    expect(new Set(signs.map((s) => s.replace(/\s/, " ")))).toEqual(
      new Set([space]),
    );
  });

  it(`leaves no English text (${code})`, () => {
    const allowed = [...SAME_EVERYWHERE, ...SAME_AS_ENGLISH[code]];
    expect(untranslated(english, textsOf(code), allowed)).toEqual([]);
  });
});

describe.each(LANGUAGES.map((l) => l.code))("brand names: %s", (code) => {
  it(`writes TIDAL in capitals (${code})`, () => {
    const wrong = Object.entries(textsOf(code)).filter(([, text]) =>
      text.includes("Tidal"),
    );
    expect(wrong).toEqual([]);
  });
});

describe.each(LANGUAGES.map((l) => l.code))("page names: %s", (code) => {
  it(`heads the Loved Tracks page with its name (${code})`, () => {
    const texts = textsOf(code);
    expect(texts["library:favorites.heading"].replace(/\u00ad/g, "")).toBe(
      texts["common:lovedTracks"],
    );
  });
});

describe.each(LANGUAGES.map((l) => l.code))("inserted names: %s", (code) => {
  afterAll(() => loadLanguage("en"));

  it(`appear as they are (${code})`, async () => {
    await loadLanguage(code);
    const name = "$t(common:play) {{count}} $t(";
    const changed = Object.entries(textsOf(code)).flatMap(([key, text]) => {
      const names = (text.replace(NESTED, "").match(PLACEHOLDER) ?? [])
        .map((p) => p.slice(2, -2))
        .filter((p) => p !== "count" && !p.includes(","));
      if (names.length === 0) return [];
      const inNested = (text.match(NESTED) ?? [])
        .flatMap((nested) => nested.match(PLACEHOLDER) ?? [])
        .map((p) => p.slice(2, -2));
      const shown = i18n.t(key as "common:play", {
        ...Object.fromEntries(names.map((n) => [n, name])),
        ...Object.fromEntries(inNested.map((n) => [n, 3])),
        count: 2,
      });
      const literal = shown.split(name).length - 1 === names.length;
      return literal && !shown.split(name).join("").includes("$t(")
        ? []
        : [`${key}: ${shown}`];
    });
    expect(changed).toEqual([]);
  });
});

describe.runIf(translated.includes("es"))("Spanish", () => {
  it("addresses nobody as tú or vos (es)", () => {
    expect(spanishYouProblems(textsOf("es"))).toEqual([]);
  });
});

describe.runIf(translated.includes("pl"))("Polish", () => {
  afterAll(() => loadLanguage("en"));

  it("picks the right form for each count (pl)", async () => {
    await loadLanguage("pl");
    expect(
      [1, 2, 5, 22].map((count) => i18n.t("common:count.tracks", { count })),
    ).toEqual(["1 utwór", "2 utwory", "5 utworów", "22 utwory"]);
  });
});

describe("fan counts", () => {
  afterAll(async () => {
    setFormatLocale("en", []);
    await loadLanguage("en");
  });

  const numbers = [0, 1, 999, 1_000, 999_950, 1_000_000, 1_200_000];
  const either = (...texts: string[]): string =>
    expect.toBeOneOf(texts) as string;
  // prettier-ignore
  const shown: Record<LanguageCode, string[]> = {
    en: ["0 fans", "1 fan", "999 fans", "1K fans", "1M fans", "1M fans", "1.2M fans"],
    de: ["0 Fans", "1 Fan", "999 Fans", "1000 Fans", "999.950 Fans", "1 Mio. Fans", "1,2 Mio. Fans"],
    es: ["0 fans", "1 fan", "999 fans", "1 mil fans", "1 M de fans", "1 M de fans", "1,2 M de fans"],
    "pt-BR": ["0 fã", "1 fã", "999 fãs", "1 mil fãs", "1 mi de fãs", "1 mi de fãs", "1,2 mi de fãs"],
    pl: ["0 fanów", "1 fan", "999 fanów", "1 tys. fanów", "1 mln fanów", "1 mln fanów", "1,2 mln fanów"],
    fr: ["0 fan", "1 fan", "999 fans", "1 k fans", "1 M de fans", "1 M de fans", "1,2 M de fans"],
    // Newer ICU versions shorten Italian thousands too.
    it: ["0 fan", "1 fan", "999 fan", either("1000 fan", "1K fan"), either("999.950 fan", "1 Mln di fan"), "1 Mln di fan", "1,2 Mln di fan"],
    sv: ["0 fans", "1 fan", "999 fans", "1 tn fans", "1 mn fans", "1 mn fans", "1,2 mn fans"],
  };

  it.each(LANGUAGES.map((l) => l.code))(
    "agree with the shortened number (%s)",
    async (code) => {
      await loadLanguage(code);
      setFormatLocale(code, []);
      expect(
        numbers.map((n) =>
          i18n.t("common:count.fans", compactCount(n)).replace(/\s/g, " "),
        ),
      ).toEqual(shown[code]);
    },
  );
});

describe("the checks", () => {
  const en = {
    "a:plain": "Play",
    "a:songs_one": "{{count}} song in <b>{{name}}</b>",
    "a:songs_other": "{{count}} songs in <b>{{name}}</b>",
  };
  const pl = {
    "a:plain": "Odtwórz",
    "a:songs_one": "{{count}} utwór w <b>{{name}}</b>",
    "a:songs_few": "{{count}} utwory w <b>{{name}}</b>",
    "a:songs_many": "{{count}} utworów w <b>{{name}}</b>",
    "a:songs_other": "{{count}} utworu w <b>{{name}}</b>",
  };

  it("accept a correct translation", () => {
    expect(keyProblems("pl", en, pl)).toEqual([]);
    expect(markupProblems("pl", en, pl)).toEqual([]);
    expect(spacingProblems(en, pl)).toEqual([]);
    expect(untranslated(en, pl, [])).toEqual([]);
  });

  it("catch missing and extra keys and plural forms", () => {
    const { "a:songs_few": _, ...noFew } = pl;
    expect(keyProblems("pl", en, noFew)).toEqual(["a:songs_few: missing"]);
    expect(keyProblems("de", en, pl)).toEqual([
      "a:songs_few: not needed",
      "a:songs_many: not needed",
    ]);
    expect(keyProblems("pl", en, { ...pl, "a:old": "x" })).toEqual([
      "a:old: not needed",
    ]);
  });

  it("need the form for millions in Spanish, French, Italian and Portuguese", () => {
    for (const code of ["es", "fr", "it", "pt-BR"])
      expect(keyProblems(code, en, en)).toEqual(["a:songs_many: missing"]);
  });

  it.each([
    ["a missing placeholder", "utwory w <b>{{name}}</b>"],
    ["a renamed placeholder", "{{liczba}} utwory w <b>{{name}}</b>"],
    ["a changed format", "{{count, number}} utwory w <b>{{name}}</b>"],
    ["a missing tag", "{{count}} utwory w {{name}}"],
    ["an unclosed tag", "{{count}} utwory w <b>{{name}}"],
  ])("catch %s", (_, text) => {
    const broken = { ...pl, "a:songs_few": text };
    expect(markupProblems("pl", en, broken)).toHaveLength(1);
  });

  it("catch a changed $t reference", () => {
    const source = { "a:x": 'Done · $t(a:y, {"count": {{n}} })' };
    const check = (text: string) =>
      markupProblems("de", source, { "a:x": text });
    expect(check('Fertig · $t(a:y, {"count": {{n}} })')).toEqual([]);
    expect(check('Fertig · $t(a:z, {"count": {{n}} })')).toHaveLength(1);
    expect(check('Fertig · $t(a:y, {"count": {{m}} })')).toHaveLength(1);
    expect(check("Fertig")).toHaveLength(1);
  });

  it("let only the form for exactly 1 leave out the count", () => {
    const noCount = "utwór w <b>{{name}}</b>";
    const check = (code: string, key: string, text = noCount) =>
      markupProblems(code, en, { [key]: text });
    expect(check("pl", "a:songs_one")).toEqual([]);
    expect(check("pl", "a:songs_many")).toHaveLength(1);
    expect(check("fr", "a:songs_one")).toHaveLength(1);
    expect(check("pt-BR", "a:songs_one")).toHaveLength(1);
    expect(check("pl", "a:songs_one", "jeden utwór")).toHaveLength(1);
  });

  it("catch empty text and stray spaces", () => {
    const check = (text: string) => spacingProblems(en, { "a:plain": text });
    expect(check("")).toEqual(["a:plain: empty"]);
    expect(check("  ")).toEqual(["a:plain: empty"]);
    expect(check(" Odtwórz")).toEqual(["a:plain: starts with a space"]);
    expect(check("Odtwórz ")).toEqual(["a:plain: ends with a space"]);
    expect(spacingProblems({ "a:x": "by " }, { "a:x": "od " })).toEqual([]);
  });

  it("catch text left in English unless it is allowed", () => {
    const check = (texts: Texts, allowed: string[] = []) =>
      untranslated(en, texts, allowed);
    expect(check({ "a:plain": "Play" })).toHaveLength(1);
    expect(check({ "a:plain": "Play" }, ["Play"])).toEqual([]);
    expect(check({ "a:songs_many": en["a:songs_other"] })).toHaveLength(1);
    expect(untranslated({ "a:x": "{{n}}%" }, { "a:x": "{{n}}%" }, [])).toEqual(
      [],
    );
  });

  it("catch tú and vos, but not tu or words containing them", () => {
    const check = (text: string) => spanishYouProblems({ "a:x": text });
    expect(check("¿Tienes una cuenta?")).toEqual(['a:x: "Tienes"']);
    expect(check("Vos podés")).toHaveLength(1);
    expect(check("Como tú.")).toHaveLength(1);
    expect(check("Archivos nuevos en tu cuenta")).toEqual([]);
  });
});
