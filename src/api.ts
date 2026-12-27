import { Channel, invoke } from "@tauri-apps/api/core";

export type Kind = "folder" | "rdp" | "ssh" | "telnet";
export type CredentialMode = "inherit" | "prompt" | "onepassword";

export interface Credential {
  mode: CredentialMode;
  username: string;
  domain: string;
  passwordRef: string;
  privateKey: string;
}

export interface Node {
  id: string;
  parentId: string | null;
  name: string;
  kind: Kind;
  host: string;
  port: number | null;
  credential: Credential;
  notes: string;
  shareClipboard: boolean;
}

export interface Document {
  version: number;
  nodes: Node[];
}

export type Prompt =
  | { kind: "text"; title: string; label: string; secret: boolean }
  | { kind: "trust"; title: string; message: string; fingerprint: string; changed: boolean };

export type SessionEvent =
  | { type: "status"; message: string }
  | { type: "connected" }
  | { type: "prompt"; id: string; prompt: Prompt }
  | { type: "closed"; error: string | null };

export type RdpInput =
  | { type: "key"; scancode: number; down: boolean }
  | { type: "mouseMove"; x: number; y: number }
  | { type: "mouseButton"; button: number; down: boolean; x: number; y: number }
  | { type: "wheel"; vertical: boolean; units: number }
  | { type: "releaseAll" }
  | { type: "focus" };

export type Answer = { text: string } | { confirm: boolean } | null;

export const DEFAULT_PORT: Record<Kind, number> = { folder: 0, rdp: 3389, ssh: 22, telnet: 23 };

export const newNode = (kind: Kind, parentId: string | null): Node => ({
  id: crypto.randomUUID(),
  parentId,
  name: "",
  kind,
  host: "",
  port: null,
  credential: { mode: "inherit", username: "", domain: "", passwordRef: "", privateKey: "" },
  notes: "",
  shareClipboard: true,
});

export const loadDocument = () => invoke<Document>("load_document");
export const saveDocument = (document: Document) => invoke<void>("save_document", { document });

export interface OpEntry {
  id: string;
  name: string;
}
export interface OpItem {
  id: string;
  title: string;
}
export interface OpField {
  label: string;
  type: string;
  purpose: string;
  reference: string;
}
export const opVaults = () => invoke<OpEntry[]>("op_vaults");
export const opItems = (vault: string) => invoke<OpItem[]>("op_items", { vault });
export const opFields = (vault: string, item: string) => invoke<OpField[]>("op_fields", { vault, item });

export function openSession(
  sessionId: string,
  nodeId: string,
  width: number,
  height: number,
  scale: number,
  onEvent: (event: SessionEvent) => void,
  onData: (data: Uint8Array) => void,
) {
  const events = new Channel<SessionEvent>();
  events.onmessage = onEvent;
  const data = new Channel<ArrayBuffer | number[]>();
  // Tauri may deliver small binary messages as a plain array.
  data.onmessage = (raw) => onData(raw instanceof ArrayBuffer ? new Uint8Array(raw) : Uint8Array.from(raw));
  return invoke<void>("open_session", { sessionId, nodeId, width, height, scale, events, data });
}

export const sessionInput = (id: string, data: string) => invoke("session_input", { id, data });
export const sessionResize = (id: string, width: number, height: number, scale = 100) =>
  invoke("session_resize", { id, width, height, scale });
export const sessionAck = (id: string, bytes: number) => invoke("session_ack", { id, bytes });
export const sessionRdpInput = (id: string, input: RdpInput) => invoke("session_rdp_input", { id, input });
export const closeSession = (id: string) => invoke("close_session", { id });
export const answerPrompt = (id: string, answer: Answer) =>
  // Dropping a text prompt counts as cancelling it.
  invoke("answer_prompt", { id, answer: answer ?? { confirm: false } });
