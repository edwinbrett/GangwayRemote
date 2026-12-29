import { useSyncExternalStore } from "react";

/** When a connection was last opened. */
export interface Recent {
  id: string;
  at: number;
}

const KEY = "recent";
/** More than are shown, as some may be deleted or in a locked folder. */
const KEPT = 50;

export function parse(text: string | null): Recent[] {
  try {
    const list = JSON.parse(text ?? "[]");
    return Array.isArray(list) ? list.filter((r) => typeof r?.id === "string" && Number.isFinite(r.at)) : [];
  } catch {
    return [];
  }
}

/** With this one first, and only once. */
export const withOpened = (list: Recent[], id: string, at: number): Recent[] => [{ id, at }, ...list.filter((r) => r.id !== id)].slice(0, KEPT);

const relative = new Intl.RelativeTimeFormat("en", { numeric: "auto" });

export function ago(at: number, now: number): string {
  const minutes = Math.floor((now - at) / 60_000);
  if (minutes < 1) return "just now";
  if (minutes < 60) return relative.format(-minutes, "minute");
  if (minutes < 24 * 60) return relative.format(-Math.floor(minutes / 60), "hour");
  const days = Math.floor(minutes / (24 * 60));
  return days < 30 ? relative.format(-days, "day") : new Date(at).toLocaleDateString();
}

let current = typeof localStorage === "undefined" ? [] : parse(localStorage.getItem(KEY));
const listeners = new Set<() => void>();

function set(next: Recent[]) {
  current = next;
  localStorage.setItem(KEY, JSON.stringify(next));
  listeners.forEach((listener) => listener());
}

export const noteOpened = (id: string) => set(withOpened(current, id, Date.now()));
export const clearRecent = () => set([]);

const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => void listeners.delete(listener);
};

/** The connections opened on this computer, last one first. */
export const useRecent = () => useSyncExternalStore(subscribe, () => current);
