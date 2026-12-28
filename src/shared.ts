import type { Credential, Gateway, Node, Tunnel } from "./api";

/** The shared folder something is in, or null if it is this computer's own. */
export function homeOf(nodes: Node[], roots: Set<string>, id: string | null): string | null {
  const seen = new Set<string>();
  for (let at = id; at && !seen.has(at); at = nodes.find((n) => n.id === at)?.parentId ?? null) {
    if (roots.has(at)) return at;
    seen.add(at);
  }
  return null;
}

const same = (a: unknown, b: unknown): boolean => {
  if (a === b) return true;
  if (!a || !b || typeof a !== "object" || typeof b !== "object") return false;
  const keys = new Set([...Object.keys(a), ...Object.keys(b)]);
  return [...keys].every((k) => same((a as Record<string, unknown>)[k], (b as Record<string, unknown>)[k]));
};

/**
 * Puts an edit onto what the connection has become since the editor opened. What both changed takes
 * the edit, and is named, so that it can be asked about first.
 */
export function rebase(before: Node, draft: Node, now: Node): { node: Node; clashes: (keyof Node)[] } {
  const node = { ...now };
  const clashes: (keyof Node)[] = [];
  for (const key of Object.keys(draft) as (keyof Node)[]) {
    if (same(draft[key], before[key]) || same(draft[key], now[key])) continue;
    if (!same(before[key], now[key])) clashes.push(key);
    Object.assign(node, { [key]: draft[key] });
  }
  return { node, clashes };
}

const LABELS: Record<string, string> = {
  parentId: "Folder",
  name: "Name",
  kind: "Type",
  host: "Address",
  port: "Port",
  credential: "Credentials",
  notes: "Notes",
  jump: "Jump host",
  gateway: "RD Gateway",
  tunnels: "Tunnels",
  serial: "Serial port settings",
  shareClipboard: "Share the clipboard",
  sound: "Sound",
  allDisplays: "Open on all displays",
  viewOnly: "View only",
  autoReconnect: "Reconnect by itself",
  command: "Commands",
  scope: "Offered on",
  confirm: "Ask before running it",
};
export const fieldLabel = (field: string) => LABELS[field] ?? "Another setting";

const MODES: Record<string, string> = { inherit: "The folder's", prompt: "Ask when connecting", onepassword: "1Password", bitwarden: "Bitwarden" };

/** A field's value, for someone who has to choose between two. */
export function fieldValue(field: string, value: unknown, nodes: Node[]): string {
  const name = (id: unknown) => nodes.find((n) => n.id === id)?.name ?? "one that is gone";
  if (field === "credential") {
    const { mode, username, domain } = value as Credential;
    const user = username && !/^(op|bw):\/\//.test(username) ? `, ${domain ? domain + "\\" : ""}${username}` : "";
    return (MODES[mode] ?? mode) + user;
  }
  if (field === "tunnels") return (value as Tunnel[]).map((t) => `${t.localPort} to ${t.host}:${t.port}`).join(", ") || "None";
  if (field === "jump") return value === null ? "The folder's" : value === "" ? "None" : name(value);
  if (field === "parentId" || field === "scope") return name(value);
  if (field === "gateway") return value === null ? "The folder's" : (value as Gateway).host || "None";
  if (field === "sound") return { here: "Play here", there: "Play there", off: "Off" }[value as string] ?? "";
  if (field === "port" && value === null) return "Standard";
  if (typeof value === "boolean") return value ? "Yes" : "No";
  if (field === "serial") return Object.values(value as object).join(" ");
  if (typeof value === "object") return "Changed";
  return String(value) || "Empty";
}
