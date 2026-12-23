import "@fontsource-variable/inter";
import ReactDOM from "react-dom/client";
import "./miniplayer.css";
import MiniPlayer from "./components/MiniPlayer";
import { applyLanguage } from "./i18n/applyLanguage";
import { readLanguagePref } from "./i18n/languages";

document.addEventListener("contextmenu", (e) => e.preventDefault());

async function main() {
  await Promise.race([
    applyLanguage(readLanguagePref()).catch(() => {}),
    new Promise<void>((resolve) => setTimeout(resolve, 2000)),
  ]);
  ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
    <MiniPlayer />,
  );
}

void main();
