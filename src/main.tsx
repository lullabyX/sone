import { getDefaultStore } from "jotai";
import ReactDOM from "react-dom/client";
import "@fontsource-variable/inter";
import App from "./App";
import { startLanguage } from "./i18n/applyLanguage";
import { readLanguagePref } from "./i18n/languages";
import { bootstrapThemeFile } from "./lib/themeFile";
import { trackWindowFocus } from "./lib/windowFocus";

/**
 * Resolve the external theme file before the first render.
 *
 * The gate is load-bearing: the file arrives over async IPC while the first
 * paint is synchronous, so without it a hand-edited theme.json shows up as a
 * visible switch a few hundred ms in. bootstrapThemeFile pushes the resolved
 * theme straight into themeAtom -- the atom is constructed at module-eval,
 * before this runs, so writing localStorage alone would not reach it.
 *
 * The language is resolved alongside it, so the first screen and the first
 * page requests already use it.
 *
 * Raced against a timeout so a stuck IPC cannot block startup. A language that
 * lands after it loads the pages again.
 */
async function main() {
  trackWindowFocus();
  let drawn = false;
  await Promise.race([
    Promise.all([
      bootstrapThemeFile().catch(() => {}),
      startLanguage(getDefaultStore(), readLanguagePref(), () => drawn).catch(
        () => {},
      ),
    ]),
    new Promise<void>((resolve) => setTimeout(resolve, 2000)),
  ]);
  drawn = true;
  ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
    <App />,
  );
}

void main();
