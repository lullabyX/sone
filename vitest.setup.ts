import { cleanup, configure, getConfig } from "@testing-library/react";
import { afterEach } from "vitest";
import { loadLanguage } from "./src/i18n";

/**
 * Vitest global setup.
 *
 * jsdom build does not expose `localStorage` on the global object,
 * provide an in-memory shim so themeFile tests can rely on it.
 */

function makeMemoryStorage(): Storage {
  const m = new Map<string, string>();
  return {
    getItem: (k: string) => (m.has(k) ? m.get(k)! : null),
    setItem: (k: string, v: string) => {
      m.set(k, String(v));
    },
    removeItem: (k: string) => {
      m.delete(k);
    },
    clear: () => m.clear(),
    key: (i: number) => Array.from(m.keys())[i] ?? null,
    get length() {
      return m.size;
    },
  };
}

if (
  typeof globalThis.localStorage === "undefined" ||
  globalThis.localStorage === null
) {
  Object.defineProperty(globalThis, "localStorage", {
    value: makeMemoryStorage(),
    configurable: true,
    writable: true,
  });
}

// On a slow runner React can commit the DOM and run its effects in a later
// task. Let those effects run before waitFor/findBy return.
const realSetImmediate = globalThis.setImmediate;
const { asyncWrapper } = getConfig();
configure({
  asyncWrapper: (cb) =>
    asyncWrapper(async () => {
      const result = await cb();
      await new Promise((resolve) => realSetImmediate(resolve));
      return result;
    }),
});

// Without globals the library doesn't do this by itself. What a test leaves
// behind could otherwise still run once the window is gone.
afterEach(cleanup);

await loadLanguage("en");
