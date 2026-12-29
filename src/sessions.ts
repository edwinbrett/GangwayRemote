import { useSyncExternalStore } from "react";

export type SessionState = "connecting" | "waiting" | "connected" | "closed";

/** The tabs of one window: which connection each is of, and how it is doing. */
export interface OpenSession {
  node: string;
  state: SessionState;
}

export interface Summary {
  /** The best of them. */
  state: SessionState;
  /** How many haven't ended. */
  open: number;
}

const ORDER: SessionState[] = ["connected", "connecting", "waiting", "closed"];

export function summarize(sessions: OpenSession[]): Summary | null {
  if (!sessions.length) return null;
  return {
    state: ORDER.find((state) => sessions.some((s) => s.state === state))!,
    open: sessions.filter((s) => s.state !== "closed").length,
  };
}

export function describe({ state, open }: Summary, inside = false): string {
  const where = inside ? " inside" : "";
  if (state === "closed") return `Disconnected${where}`;
  if (open > 1) return `${open} open sessions${where}`;
  return (state === "connected" ? "Connected" : "Connecting") + where;
}

// The list is in the main window, but tabs can be in any.
let all: OpenSession[] = [];
let own: { from: string; sessions: OpenSession[] } | null = null;
const windows = new Map<string, OpenSession[]>();
const listeners = new Set<() => void>();
const channel = typeof window === "undefined" ? null : new BroadcastChannel("sessions");

function update(from: string, sessions: OpenSession[]) {
  if (sessions.length) windows.set(from, sessions);
  else windows.delete(from);
  all = [...windows.values()].flat();
  listeners.forEach((listener) => listener());
}
channel?.addEventListener("message", ({ data }) => {
  if (data.from) update(data.from, data.sessions);
  else if (own) channel.postMessage(own);
});
// The others answer with theirs.
channel?.postMessage({});

/** Tells every window which sessions this one has. */
export function report(from: string, sessions: OpenSession[]) {
  own = { from, sessions };
  update(from, sessions);
  channel?.postMessage(own);
}

const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => void listeners.delete(listener);
};

/** The sessions of all windows. */
export const useSessions = () => useSyncExternalStore(subscribe, () => all);
