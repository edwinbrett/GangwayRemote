import { useLayoutEffect, type RefObject } from "react";

/** Web pages are drawn over everything else in the window, so they have to make way for these. */
const open = new Set<HTMLElement>();
const listeners = new Set<() => void>();
const tell = () => listeners.forEach((listener) => listener());

/** Counts an element as lying over the window while it exists. `moved` says when it has another place. */
export function useOverlay(ref: RefObject<HTMLElement | null>, ...moved: unknown[]) {
  useLayoutEffect(() => {
    const element = ref.current!;
    open.add(element);
    tell();
    return () => {
      open.delete(element);
      tell();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, moved);
}

export function onOverlays(listener: () => void) {
  listeners.add(listener);
  return () => void listeners.delete(listener);
}

/** A dialog dims the whole window, and a menu covers only its own place. */
export const isCovered = (area: DOMRect) =>
  [...open].some((element) => {
    if (element instanceof HTMLDialogElement) return true;
    const r = element.getBoundingClientRect();
    return r.left < area.right && r.right > area.left && r.top < area.bottom && r.bottom > area.top;
  });
