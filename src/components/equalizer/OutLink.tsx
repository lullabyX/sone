import type { ReactNode } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";

interface OutLinkProps {
  href: string;
  children?: ReactNode;
}

/** Opens in the browser. */
export default function OutLink({ href, children }: OutLinkProps) {
  return (
    <button
      type="button"
      role="link"
      onClick={() => openUrl(href).catch(() => {})}
      className="text-th-text-secondary underline underline-offset-2 hover:text-th-text-primary"
    >
      {children}
    </button>
  );
}
