import { Channel, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

export type Kind = "folder" | "rdp" | "ssh" | "telnet" | "vnc" | "serial" | "web" | "powershell" | "hyperv" | "services" | "events";
export type CredentialMode = "inherit" | "prompt" | "onepassword" | "bitwarden";
/** Apps that keep passwords, and have an SSH agent. */
export type Manager = "onepassword" | "bitwarden";

export interface Credential {
  mode: CredentialMode;
  username: string;
  domain: string;
  passwordRef: string;
  privateKey: string;
  /** Sign in over SSH through an SSH agent instead of with `privateKey`. */
  sshAgent: boolean;
  agentApp: Manager;
  /** Fingerprint. Empty for any key the server accepts. */
  agentKey: string;
  agentKeyName: string;
}

export interface Node {
  id: string;
  parentId: string | null;
  name: string;
  kind: Kind;
  /** For a serial connection, the port's name. For a web page, its address. */
  host: string;
  port: number | null;
  credential: Credential;
  notes: string;
  shareClipboard: boolean;
  /** RDP only: where to play what the server plays. */
  sound: "here" | "there" | "off";
  /** RDP only: open in full screen on every display. */
  allDisplays: boolean;
  /** VNC only: watch without touching. */
  viewOnly: boolean;
  autoReconnect: boolean;
  /** The SSH connection to go through. Empty to connect directly, null for the folder's. */
  jump: string | null;
  /** The Remote Desktop Gateway for RDP. An empty host is none, null is the folder's. */
  gateway: Gateway | null;
  /** SSH only. */
  tunnels: Tunnel[];
  serial: Serial;
  /** From quick connect, and not saved. */
  quick?: true;
}

export interface Gateway {
  host: string;
  /** "inherit" signs in as at the server. */
  credential: Credential;
}

/** How a serial port is set up. The other end has to be set the same. */
export interface Serial {
  baud: number;
  dataBits: number;
  parity: "none" | "odd" | "even";
  stopBits: number;
  flow: "none" | "xonxoff" | "rtscts";
}

/** A port on this computer that leads to `host:port` as the SSH server sees it. */
export interface Tunnel {
  localPort: number;
  host: string;
  port: number;
}
export interface OpenTunnel extends Tunnel {
  /** Why it isn't open, or why the last connection through it failed. */
  error: string | null;
}

/** Saved commands, typed into a terminal when run. */
export interface Task {
  id: string;
  name: string;
  command: string;
  /** The folder or connection it is for, or null for every terminal connection. */
  scope: string | null;
  confirm: boolean;
}

export interface Document {
  version: number;
  nodes: Node[];
  tasks: Task[];
}

export type Prompt =
  | { kind: "text"; title: string; label: string; secret: boolean }
  | { kind: "trust"; title: string; message: string; fingerprint: string; changed: boolean }
  | { kind: "confirm"; title: string; message: string; yes: string; no: string };

export type SessionEvent =
  | { type: "status"; message: string }
  | { type: "connected" }
  | { type: "waiting"; error: string; seconds: number }
  | { type: "prompt"; id: string; prompt: Prompt }
  | ({ type: "transfer" } & Transfer)
  | { type: "tunnels"; tunnels: OpenTunnel[] }
  | { type: "closed"; error: string | null };

export interface FileEntry {
  name: string;
  /** Also true for a link to a folder. */
  folder: boolean;
  link: boolean;
  size: number;
  /** Seconds since 1970. */
  modified: number | null;
}
export interface Listing {
  path: string;
  entries: FileEntry[];
}
/** A file or folder being copied to or from a server. */
export interface Transfer {
  id: string;
  name: string;
  upload: boolean;
  state: "queued" | "running" | "done" | "failed" | "cancelled";
  done: number;
  total: number;
  error: string | null;
  local: string;
  remote: string;
}
export const underWay = (t: Transfer) => t.state === "queued" || t.state === "running";

export type DesktopInput =
  /** RDP takes a key's place on the keyboard, and VNC what it types. */
  | { type: "key"; scancode: number; down: boolean }
  | { type: "symbol"; keysym: number; down: boolean }
  | { type: "mouseMove"; x: number; y: number }
  | { type: "mouseButton"; button: number; down: boolean; x: number; y: number }
  | { type: "wheel"; vertical: boolean; units: number }
  | { type: "releaseAll" }
  | { type: "focus" };

export type Answer = { text: string } | { confirm: boolean } | null;

export const DEFAULT_PORT: Record<Kind, number> = { folder: 0, rdp: 3389, ssh: 22, telnet: 23, vnc: 5900, serial: 0, web: 0, powershell: 5985, hyperv: 5985, services: 5985, events: 5985 };

/** Shown next to a connection's name. */
const BADGES: Partial<Record<Kind, string>> = { telnet: "TEL", serial: "COM", powershell: "PS", hyperv: "VM", services: "SVC", events: "EVT" };
export const badge = (kind: Kind) => BADGES[kind] ?? kind.toUpperCase();
/** Goes through Windows' own remote management. */
export const isManaged = (kind: Kind) => kind === "powershell" || kind === "hyperv" || kind === "services" || kind === "events";
export const isDesktop = (kind: Kind) => kind === "rdp" || kind === "vnc";

export const NO_CREDENTIAL: Credential = { mode: "inherit", username: "", domain: "", passwordRef: "", privateKey: "", sshAgent: false, agentApp: "onepassword", agentKey: "", agentKeyName: "" };

export const newNode = (kind: Kind, parentId: string | null): Node => ({
  id: crypto.randomUUID(),
  parentId,
  name: "",
  kind,
  host: "",
  port: null,
  credential: NO_CREDENTIAL,
  notes: "",
  shareClipboard: true,
  sound: "here",
  allDisplays: false,
  viewOnly: false,
  autoReconnect: true,
  jump: null,
  gateway: null,
  tunnels: [],
  serial: { baud: 9600, dataBits: 8, parity: "none", stopBits: 1, flow: "none" },
});

/** Two people changed the same fields of something. */
export interface Clash {
  key: string;
  id: string;
  task: boolean;
  fields: string[];
  mine: Record<string, unknown>;
  theirs: Record<string, unknown>;
  /** Who made the other change. */
  change: { by: string; at: number } | null;
}
/** A folder that a team shares through an encrypted file. Its id is the folder's. */
export interface SharedFile {
  id: string;
  name: string;
  path: string;
  /** Where its password is kept, or empty to ask. */
  passwordRef: string;
  locked: boolean;
  newPassword: boolean;
  problem: string | null;
  /** Has changes that aren't in the file yet. */
  unsent: boolean;
  clashes: Clash[];
}
/** This computer's own connections together with those in shared folders that are unlocked. */
export interface Library {
  /** Higher is newer. */
  serial: number;
  document: Document;
  shared: SharedFile[];
  /** How this computer signs in to things in shared folders, by id, where it isn't as the folder says. */
  personal: Record<string, Credential>;
}
export const loadLibrary = () => invoke<Library>("load_library");
/** `before` is what the change was made to. */
export const saveLibrary = (before: Document, after: Document) => invoke<Library>("save_library", { before, after });
export const onLibrary = (listener: (library: Library) => void) => listen<Library>("library", (event) => listener(event.payload));
export const sharedCreate = (path: string, password: string, passwordRef: string, node: Node) => invoke<Library>("shared_create", { path, password, passwordRef, node });
export const sharedOpen = (path: string, password: string, passwordRef: string) => invoke<Library>("shared_open", { path, password, passwordRef });
/** Without a password, it is read from where it is kept. */
export const sharedUnlock = (id: string, password: string | null) => invoke<Library>("shared_unlock", { id, password });
export const sharedSettings = (id: string, path: string, passwordRef: string) => invoke<Library>("shared_settings", { id, path, passwordRef });
export const sharedPassword = (id: string, password: string) => invoke<Library>("shared_password", { id, password });
export const sharedRemove = (id: string) => invoke<Library>("shared_remove", { id });
export const sharedResolve = (id: string, key: string, mine: boolean) => invoke<Library>("shared_resolve", { id, key, mine });
/** Null goes by what the shared folder says again. */
export const sharedPersonal = (id: string, credential: Credential | null) => invoke<Library>("shared_personal", { id, credential });
/** Null if nothing was chosen. The name is for a new file. */
/** A folder on this computer that a server may use. */
export interface LocalFolder {
  path: string;
  readOnly: boolean;
}
export const foldersGet = (id: string) => invoke<LocalFolder[]>("folders_get", { id });
export const foldersSet = (id: string, folders: LocalFolder[]) => invoke<void>("folders_set", { id, folders });

export const pickShared = (name: string | null) => invoke<string | null>("pick_shared", { name });

/** What is saved now, for windows that don't hold it themselves. */
export const currentDocument = () => invoke<Document>("current_document");

/** Connections found in an .rdp file, or a document from Royal TS or Remote Desktop Manager. Nothing is saved yet. */
export const readImport = (contents: ArrayBuffer) => invoke<{ nodes: Node[]; notes: string[] }>("read_import", contents);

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

/** An item to sign in with. All but the name and detail are references, or empty. */
export interface BitwardenItem {
  id: string;
  name: string;
  detail: string;
  username: string;
  password: string;
  privateKey: string;
}
/** Null if the vault has to be unlocked first. */
export const bitwardenItems = () => invoke<BitwardenItem[] | null>("bitwarden_items");
export const bitwardenUnlock = (password: string) => invoke("bitwarden_unlock", { password });
export const bitwardenLock = () => invoke("bitwarden_lock");
export const bitwardenUnlocked = () => invoke<boolean>("bitwarden_unlocked");

/** Public keys in an SSH agent. */
export interface AgentKey {
  fingerprint: string;
  name: string;
}
export const sessionBreak = (id: string) => invoke("session_break", { id });
/** Names of the ports on this computer. */
export const serialPorts = () => invoke<string[]>("serial_ports");
/** Each character is one byte. */
export const sessionInputBytes = (id: string, data: string) => invoke("session_input_bytes", { id, data });
/** Null if there is no text on it. */
export const clipboardText = () => invoke<string | null>("clipboard_text");
export const agentKeys = (app: Manager) => invoke<AgentKey[]>("agent_keys", { app });

/** What a tab takes along to another window. */
export interface Resume {
  sessionId: string;
  status: Status;
  /** A terminal's contents. Desktops are sent again by the session. */
  screen: { cols: number; rows: number; text: string } | null;
  /** Still to be run once the session is ready. */
  command?: string;
}
export interface Status {
  state: "connecting" | "connected" | "closed";
  message: string;
  error: string | null;
  /** The connection dropped, and is made again at this time. */
  waiting: { error: string; until: number } | null;
  prompts: { id: string; prompt: Prompt }[];
  transfers: Transfer[];
  tunnels: OpenTunnel[];
}
/** The file panel of a tab. */
export interface FilesView {
  open: boolean;
  /** Empty for the home folder. */
  path: string;
}
export interface MovingTab {
  node: Node;
  resume: Resume;
  files?: FilesView;
  full?: Full;
}
/** A tab that fills the screen, in a window made for it. */
export interface Full {
  all: boolean;
  /** The window to go back to. Null for one of its own. */
  back: string | null;
}
/** Where a new window goes. */
export type Place = "anywhere" | "cursor" | "full" | "all";
/** In real pixels. */
export interface Display {
  x: number;
  y: number;
  width: number;
  height: number;
  scale: number;
  primary: boolean;
}

type OnEvent = (event: SessionEvent) => void;
type OnData = (data: Uint8Array) => void;

function channels(onEvent: OnEvent, onData: OnData) {
  const events = new Channel<SessionEvent>();
  events.onmessage = onEvent;
  const data = new Channel<ArrayBuffer | number[]>();
  // Tauri may deliver small binary messages as a plain array.
  data.onmessage = (raw) => onData(raw instanceof ArrayBuffer ? new Uint8Array(raw) : Uint8Array.from(raw));
  return { events, data };
}

export function openSession(
  sessionId: string,
  node: Node,
  width: number,
  height: number,
  scale: number,
  onEvent: OnEvent,
  onData: OnData,
) {
  return invoke<void>("open_session", { sessionId, nodeId: node.id, quick: node.quick ? node : null, width, height, scale, ...channels(onEvent, onData) });
}

export type WebEvent = { type: "loading" } | { type: "loaded"; url: string } | { type: "focus" } | { type: "open"; url: string };
export type WebAction = "back" | "forward" | "reload" | "focus" | { to: string };
/** Where a web page goes in the window. It is drawn over whatever is there. */
export interface WebPlace {
  x: number;
  y: number;
  width: number;
  height: number;
  visible: boolean;
}
export interface OpenedPage {
  url: string;
  /** There is a saved sign-in to fill in. */
  fills: boolean;
}
const channel = <T>(onMessage: (message: T) => void) => {
  const made = new Channel<T>();
  made.onmessage = onMessage;
  return made;
};
const which = (node: Node) => ({ nodeId: node.id, quick: node.quick ? node : null });
export const webOpen = (sessionId: string, node: Node, place: WebPlace, onEvent: (event: WebEvent) => void, onSession: OnEvent) =>
  invoke<OpenedPage>("web_open", { sessionId, ...which(node), place, events: channel(onEvent), session: channel(onSession) });
/** Null if the page is gone. */
export const webAttach = (id: string, onEvent: (event: WebEvent) => void) => invoke<OpenedPage | null>("web_attach", { id, events: channel(onEvent) });
export const webPlace = (id: string, place: WebPlace) => invoke("web_place", { id, place });
export const webGo = (id: string, action: WebAction) => invoke("web_go", { id, action });
/** Puts the saved sign-in into the page, and says what it did. */
export const webFill = (id: string, node: Node, onEvent: OnEvent) => invoke<string>("web_fill", { id, ...which(node), events: channel(onEvent) });
export const webClose = (id: string) => invoke("web_close", { id });

/** Connects again now instead of when the wait is over. */
export const retrySession = (id: string) => invoke<void>("session_retry", { id });

/** Stops a session's output and says how much was sent. Null if it has ended. */
export const holdSession = (id: string) => invoke<{ events: number; data: number } | null>("hold_session", { id });
export const attachSession = (id: string, onEvent: OnEvent, onData: OnData) =>
  invoke<boolean>("attach_session", { id, ...channels(onEvent, onData) });

/** Passes a tab to the window with this label, or to a new window. */
export const handOff = (tab: MovingTab, to: string | null, place: Place) =>
  invoke<void>("hand_off", { tab, sessionId: tab.resume.sessionId, to, place });
export const displays = () => invoke<Display[]>("displays");
export const takeHandoffs = () => invoke<MovingTab[]>("take_handoffs");
export const windowUnderCursor = () => invoke<string | null>("window_under_cursor");
export const otherWindows = () => invoke<number>("other_windows");

/** An empty path is the user's home folder. */
export const listFiles = (id: string, path: string) => invoke<Listing>("files_list", { id, path });
export const makeFolder = (id: string, path: string) => invoke<void>("files_make_folder", { id, path });
export const renameFile = (id: string, from: string, to: string) => invoke<void>("files_rename", { id, from, to });
export const deleteFiles = (id: string, paths: string[]) => invoke<void>("files_delete", { id, paths });
export const uploadFiles = (id: string, paths: string[], folder: string) => invoke<void>("files_upload", { id, paths, folder });
/** Goes to the Downloads folder unless another is given. */
export const downloadFiles = (id: string, paths: string[], folder: string | null) => invoke<void>("files_download", { id, paths, folder });
export const cancelTransfer = (id: string, transfer: string) => invoke<void>("files_cancel", { id, transfer });
export const showLocal = (path: string) => invoke<void>("show_local", { path });
export const pickFiles = () => invoke<string[]>("pick_files");
export const pickFolder = () => invoke<string | null>("pick_folder");

export const sessionInput = (id: string, data: string) => invoke("session_input", { id, data });
export const sessionResize = (id: string, width: number, height: number, scale = 100) =>
  invoke("session_resize", { id, width, height, scale });
export const sessionAck = (id: string, bytes: number) => invoke("session_ack", { id, bytes });
export const sessionDesktopInput = (id: string, input: DesktopInput) => invoke("session_desktop_input", { id, input });
export const closeSession = (id: string) => invoke("close_session", { id });
export const answerPrompt = (id: string, answer: Answer) =>
  // Dropping a text prompt counts as cancelling it.
  invoke("answer_prompt", { id, answer: answer ?? { confirm: false } });
