import { useEffect } from "react";
import { useAtomValue, useStore } from "jotai";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  followSystemThemeAtom,
  systemThemesAtom,
  themeAtom,
} from "../atoms/theme";
import { isDarkTheme, themesEqual } from "../lib/theme";

/** Swaps the theme with the desktop's dark and light mode. A theme picked
 *  while following is kept for the mode the desktop is in. */
export function useSystemTheme(): void {
  const store = useStore();
  const follow = useAtomValue(followSystemThemeAtom);

  useEffect(() => {
    if (!follow) return;
    let mode: "dark" | "light" | null = null;
    let active = true;

    const apply = (dark: boolean) => {
      const next = dark ? "dark" : "light";
      if (!active || next === mode) return;
      let themes = store.get(systemThemesAtom);
      const current = store.get(themeAtom);
      // Just turned on: the theme in use becomes the one for its own mode.
      if (
        mode === null &&
        !themesEqual(current, themes.dark) &&
        !themesEqual(current, themes.light)
      ) {
        themes = {
          ...themes,
          [isDarkTheme(current) ? "dark" : "light"]: current,
        };
        store.set(systemThemesAtom, themes);
      }
      mode = next;
      store.set(themeAtom, themes[next]);
    };

    const unsub = store.sub(themeAtom, () => {
      if (!mode) return;
      const theme = store.get(themeAtom);
      store.set(systemThemesAtom, (prev) => ({ ...prev, [mode!]: theme }));
    });
    const unlisten = listen<boolean>("system-dark-changed", (e) =>
      apply(e.payload),
    );
    invoke<boolean | null>("get_system_dark")
      .then((dark) => {
        if (typeof dark === "boolean" && mode === null) apply(dark);
      })
      .catch(() => {});

    return () => {
      active = false;
      unsub();
      void unlisten.then((off) => off());
    };
  }, [follow, store]);
}
