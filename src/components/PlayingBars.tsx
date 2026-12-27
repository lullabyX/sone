import { useEffect, useRef } from "react";
import { registerPlayingBars } from "../lib/playingBarsSurface";

/**
 * The bouncing bars on the playing row of a track list. While the page is
 * still they are drawn by a surface of their own (see playingBarsSurface).
 */
export default function PlayingBars() {
  const ref = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (ref.current) return registerPlayingBars(ref.current);
  }, []);

  return (
    <div ref={ref} className="flex items-end gap-[3px] h-4">
      <span className="w-[3px] h-full bg-th-accent rounded-full playing-bar" />
      <span
        className="w-[3px] h-full bg-th-accent rounded-full playing-bar"
        style={{ animationDelay: "0.2s" }}
      />
      <span
        className="w-[3px] h-full bg-th-accent rounded-full playing-bar"
        style={{ animationDelay: "0.4s" }}
      />
    </div>
  );
}
