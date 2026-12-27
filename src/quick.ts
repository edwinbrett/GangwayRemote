/** Reads what someone types to connect without saving a connection first. */

export type QuickKind = "rdp" | "ssh" | "telnet" | "vnc" | "serial" | "web";

export interface Address {
  /** The likeliest first. Only one if the address names it. */
  kinds: QuickKind[];
  host: string;
  port: number | null;
  username: string;
}

const KINDS: QuickKind[] = ["rdp", "ssh", "telnet", "vnc"];
const PORTS: Record<number, QuickKind> = { 22: "ssh", 23: "telnet", 3389: "rdp", 5900: "vnc", 5901: "vnc" };

/** `COM3`, `/dev/ttyUSB0` or a virtual machine's `\\.\pipe\name`. */
const SERIAL = /^(?:serial:\/\/)?(com\d+|\/dev\/[\w./-]+|\\\\\.\\pipe\\.+)$/i;

const WEB = /^https?:\/\/[^\s/]+\S*$/i;

/** The same with `https://` in front if it names no other. */
export const webAddress = (text: string) => (!text.trim() || text.includes("://") ? text.trim() : `https://${text.trim()}`);
/** What to call a page without a name. */
export const shortAddress = (address: string) => address.trim().replace(/^https?:\/\//i, "").replace(/\/$/, "");

/** Understands `[ssh://][user@]host[:port]`. IPv6 needs brackets to have a port. */
export function parseAddress(text: string, preferred: QuickKind = "rdp"): Address | null {
  const serial = text.trim().match(SERIAL);
  if (serial) return { kinds: ["serial"], host: serial[1], port: null, username: "" };
  if (WEB.test(text.trim())) return { kinds: ["web"], host: text.trim(), port: null, username: "" };
  const [, scheme, rest] = text.trim().match(/^(?:(rdp|ssh|telnet|vnc):\/\/)?(.+?)\/?$/i) ?? [];
  if (!rest) return null;
  // User names may contain an @ themselves.
  const at = rest.lastIndexOf("@");
  const username = at > 0 ? rest.slice(0, at) : "";
  const address = rest.slice(at + 1);
  const match =
    address.match(/^\[([0-9a-f:.]+(?:%\w+)?)\](?::(\d{1,5}))?$/i) ??
    address.match(/^((?:[0-9a-f]*:){2,}[0-9a-f.]*(?:%\w+)?)$/i) ??
    address.match(/^([\p{L}\p{N}_](?:[\p{L}\p{N}._-]*[\p{L}\p{N}_])?\.?)(?::(\d{1,5}))?$/u);
  if (!match || at === 0 || /\s/.test(username)) return null;
  const port = match[2] ? Number(match[2]) : null;
  if (port !== null && (port < 1 || port > 65535)) return null;
  const first = (port && PORTS[port]) || preferred;
  const kinds = scheme ? [scheme.toLowerCase() as QuickKind] : [first, ...KINDS.filter((k) => k !== first)];
  return { kinds, host: match[1], port, username };
}

/** True for text that is more likely an address than part of a name. */
export const looksLikeAddress = (text: string) => /[.:@]/.test(text) || SERIAL.test(text.trim());
