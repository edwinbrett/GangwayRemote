import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { useOverlay } from "./overlays";

export function Menu({ x, y, opener, onClose, children }: {
  x: number;
  y: number;
  /** A button that opens and closes the menu itself. */
  opener?: HTMLElement | null;
  onClose: () => void;
  children: ReactNode;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const before = useRef(document.activeElement as HTMLElement | null);
  const [at, setAt] = useState({ left: x, top: y });
  useLayoutEffect(() => {
    const { width, height } = ref.current!.getBoundingClientRect();
    setAt({ left: Math.min(x, window.innerWidth - width - 4), top: Math.min(y, window.innerHeight - height - 4) });
    ref.current!.querySelector<HTMLElement>("button:enabled")?.focus();
  }, [x, y]);
  useOverlay(ref, at.left, at.top);
  useEffect(() => {
    const outside = (e: PointerEvent) => ![ref.current, opener].some((el) => el?.contains(e.target as globalThis.Node)) && onClose();
    window.addEventListener("pointerdown", outside, true);
    window.addEventListener("blur", onClose);
    return () => {
      window.removeEventListener("pointerdown", outside, true);
      window.removeEventListener("blur", onClose);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  const key = (event: React.KeyboardEvent) => {
    const items = [...ref.current!.querySelectorAll<HTMLElement>("button:enabled")];
    const step = { ArrowDown: 1, ArrowUp: -1 }[event.key];
    if (event.key === "Escape") {
      onClose();
      before.current?.focus();
    }
    else if (step) items[(items.indexOf(document.activeElement as HTMLElement) + step + items.length) % items.length].focus();
    else return;
    event.preventDefault();
  };
  return (
    <div ref={ref} className="menu" role="menu" style={at} onKeyDown={key} onClick={onClose}>
      {children}
    </div>
  );
}
