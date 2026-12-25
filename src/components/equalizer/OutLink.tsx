import type { ReactNode } from "react";
import { openPage } from "./links";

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
      onClick={() => openPage(href)}
      className="text-th-text-secondary underline underline-offset-2 hover:text-th-text-primary"
    >
      {children}
    </button>
  );
}
