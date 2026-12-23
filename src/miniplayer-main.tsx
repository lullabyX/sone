import "@fontsource-variable/inter";
import ReactDOM from "react-dom/client";
import "./miniplayer.css";
import MiniPlayer from "./components/MiniPlayer";
import { followLanguage } from "./i18n/showLanguage";

document.addEventListener("contextmenu", (e) => e.preventDefault());

async function main() {
  await Promise.race([
    followLanguage().catch(() => {}),
    new Promise<void>((resolve) => setTimeout(resolve, 2000)),
  ]);
  ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
    <MiniPlayer />,
  );
}

void main();
