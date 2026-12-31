import { afterEach, describe, expect, it } from "vitest";
import {
  compactCount,
  formatDate,
  formatExactKhz,
  formatFixed,
  formatKhz,
  formatMinutes,
  formatNumber,
  formatPercent,
  formatUpperCase,
  setFormatLocale,
} from "./localeFormat";

const date = new Date(2020, 5, 25, 15, 4, 5);
const long = { year: "numeric", month: "long", day: "numeric" } as const;
const short = { year: "numeric", month: "numeric", day: "numeric" } as const;

afterEach(() => setFormatLocale("en", ["en_US.UTF-8"]));

describe("before a language is set", () => {
  it("formats as US English", () => {
    expect(formatNumber(1234567)).toBe("1,234,567");
    expect(compactCount(1234567).formatted).toBe("1.2M");
    expect(formatDate(date, long)).toBe("June 25, 2020");
    expect(formatDate(date, short)).toBe("6/25/2020");
    expect(formatUpperCase("June")).toBe("JUNE");
  });
});

describe("setFormatLocale", () => {
  it("formats in the app language", () => {
    setFormatLocale("de", []);
    expect(formatNumber(1234567)).toBe("1.234.567");
    expect(compactCount(1234567).formatted).toBe("1,2\u00a0Mio.");
    expect(formatDate(date, long)).toBe("25. Juni 2020");
    expect(formatUpperCase("März")).toBe("MÄRZ");
  });

  it("uses the system's region when it speaks the app language", () => {
    // Spain leaves four digits ungrouped, Argentina doesn't.
    setFormatLocale("es", []);
    expect(formatNumber(1234)).toBe("1234");
    setFormatLocale("es", ["es_AR.UTF-8"]);
    expect(formatNumber(1234)).toBe("1.234");
    setFormatLocale("en", ["en_GB.UTF-8"]);
    expect(formatDate(date, short)).toBe("25/06/2020");
    setFormatLocale("de", ["de_CH@euro"]);
    expect(formatNumber(1234567)).toMatch(/^1[’']234[’']567$/);
  });

  it("skips system locales without a region or in another language", () => {
    setFormatLocale("es", ["en_US", "es", "es_AR"]);
    expect(formatNumber(1234)).toBe("1.234");
  });

  it("ignores the system's region when its language differs", () => {
    setFormatLocale("de", ["en_US"]);
    expect(formatNumber(1234567)).toBe("1.234.567");
    expect(formatDate(date, short)).toBe("25.6.2020");
  });

  it("falls back to the language code when a system tag is invalid", () => {
    setFormatLocale("de", ["de_!!", "de_", "C.UTF-8", ""]);
    expect(formatNumber(1234567)).toBe("1.234.567");
  });
});

describe("formatFixed", () => {
  it("writes English numbers like toFixed", () => {
    for (const n of [0, 0.86, -0.04, -6.02, 1.25, 22.05, 1234.5]) {
      expect(formatFixed(n, 1)).toBe(n.toFixed(1));
      expect(formatFixed(n, 3)).toBe(n.toFixed(3));
    }
  });

  it("uses the decimal sign of the app language", () => {
    setFormatLocale("de", []);
    expect(formatFixed(-6.02, 1)).toBe("-6,0");
    expect(formatFixed(1234.5, 1)).toBe("1234,5");
  });
});

describe("formatKhz", () => {
  it("shows a decimal only where the rate has one", () => {
    const rates = [48_000, 44_100, 22_050, 2_822_400];
    expect(rates.map(formatKhz)).toEqual(["48", "44.1", "22.1", "2822.4"]);
    setFormatLocale("de", []);
    expect(rates.map(formatKhz)).toEqual(["48", "44,1", "22,1", "2822,4"]);
  });
});

describe("formatExactKhz", () => {
  it("keeps every decimal and doesn't group thousands", () => {
    const rates = [48_000, 22_050, 2_822_400];
    expect(rates.map(formatExactKhz)).toEqual(["48", "22.05", "2822.4"]);
    setFormatLocale("de", []);
    expect(rates.map(formatExactKhz)).toEqual(["48", "22,05", "2822,4"]);
  });
});

describe("formatPercent", () => {
  it("spaces the sign the way the language does", () => {
    expect(formatPercent(7)).toBe("7%");
    expect(formatPercent(100)).toBe("100%");
    setFormatLocale("de", []);
    expect(formatPercent(7)).toBe("7\u00a0%");
    setFormatLocale("it", []);
    expect(formatPercent(7)).toBe("7%");
  });

  it("spaces it like the app's texts, also where the region doesn't", () => {
    // Mexico writes "7%" and Switzerland "7%", but the texts say "7 %".
    setFormatLocale("es", ["es_MX.UTF-8"]);
    expect(formatPercent(7)).toBe("7\u00a0%");
    setFormatLocale("de", ["de_CH.UTF-8"]);
    expect(formatPercent(7)).toBe("7\u00a0%");
  });
});

describe("formatMinutes", () => {
  it("writes hours and minutes with the language's short units", () => {
    expect(formatMinutes(26)).toBe("26 min");
    expect(formatMinutes(65)).toBe("1 hr 5 min");
    setFormatLocale("de", []);
    expect(formatMinutes(65)).toBe("1 Std. 5 Min.");
    setFormatLocale("pl", []);
    expect(formatMinutes(65)).toBe("1 godz. 5 min");
  });
});

describe("formatDate", () => {
  it("shows the date and time when no fields are given", () => {
    expect(formatDate(date, {})).toBe(date.toLocaleString("en-US"));
  });

  it("doesn't throw on an unreadable date", () => {
    expect(formatDate(new Date("nope"), long)).toBe("Invalid Date");
  });
});
