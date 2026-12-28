import { getCurrentWindow } from "@tauri-apps/api/window";
import { useEffect, useState } from "react";

/** Long enough to read it when the desktop fills the screen. */
const SHOWN = 3500;

/** The bar at the top of a full screen. It hides, and comes back when the pointer is at the edge. */
export function FullBar({ name, onLeave }: { name: string; onLeave: () => void }) {
  const [shown, setShown] = useState(true);
  useEffect(() => {
    const timer = window.setTimeout(() => setShown(false), SHOWN);
    return () => window.clearTimeout(timer);
  }, []);
  return (
    <div className="full-bar" data-shown={shown}>
      <div>
        <span>{name}</span>
        <button onClick={() => getCurrentWindow().minimize()}>Minimize</button>
        <button className="primary" title="Ctrl+Alt+Break" onClick={onLeave}>
          Leave full screen
        </button>
      </div>
    </div>
  );
}
