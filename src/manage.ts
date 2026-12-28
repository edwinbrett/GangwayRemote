import type { Kind } from "./api";

export interface Service {
  id: string;
  name: string;
  /** As Windows says it: Running, Stopped, "Start Pending" and so on. */
  state: string;
  mode: string;
  delayed: boolean;
  account: string;
  about: string;
}
export interface Machine {
  id: string;
  name: string;
  state: string;
  status: string;
  cpu: number;
  /** In bytes. */
  memory: number;
  /** In seconds. */
  uptime: number;
  addresses: string[];
}
export type Item = Service | Machine;

/** One entry of a Windows event log. */
export interface WindowsEvent {
  id: string;
  /** What kind of event it is, which is what people search the web for. */
  event: number;
  /** From 1, critical, to 5, verbose. 0 counts as information. */
  level: number;
  source: string;
  /** In milliseconds since 1970, or 0. */
  time: number;
  audit: "failure" | "success" | "";
  message: string;
}

export interface Answer {
  items?: Item[];
  /** Names of event logs that have something in them. */
  logs?: string[];
  events?: WindowsEvent[];
  /** There are older events than these. */
  more?: boolean;
  /** Running services that stop along with one. */
  dependents?: string[];
  error?: string;
}

export interface Action {
  id: string;
  label: string;
  /** Asks first, with this explanation. */
  warning?: string;
}

const SERVICE = {
  start: { id: "start", label: "Start" },
  stop: { id: "stop", label: "Stop", warning: "Whatever uses this service stops working until it is started again." },
  restart: { id: "restart", label: "Restart", warning: "Whatever uses this service is interrupted for a moment." },
};
const MACHINE = {
  start: { id: "start", label: "Start" },
  shutdown: { id: "shutdown", label: "Shut down", warning: "Windows or Linux in the machine is asked to shut down. Unsaved work in it can be lost." },
  save: { id: "save", label: "Save" },
  pause: { id: "pause", label: "Pause" },
  resume: { id: "resume", label: "Resume" },
  reset: { id: "reset", label: "Reset", warning: "It restarts without shutting down first, as with the reset button of a computer. Unsaved data in it is lost." },
  off: { id: "off", label: "Turn off", warning: "It stops without shutting down first, as if the power went out. Unsaved data in it is lost." },
  checkpoint: { id: "checkpoint", label: "Checkpoint" },
};

/** What can be done with an item in the state it is in. */
export function actionsFor(kind: Kind, item: Item): Action[] {
  if (kind === "services") {
    if (item.state === "Stopped") return (item as Service).mode === "Disabled" ? [] : [SERVICE.start];
    return item.state === "Running" ? [SERVICE.stop, SERVICE.restart] : [];
  }
  const { start, shutdown, save, pause, resume, reset, off, checkpoint } = MACHINE;
  switch (item.state) {
    case "Off":
    case "Saved":
      return [start, checkpoint];
    case "Running":
      return [shutdown, save, pause, reset, off, checkpoint];
    case "Paused":
      return [resume, save, reset, off, checkpoint];
    default:
      // On its way somewhere, or stuck there.
      return [off];
  }
}

/** How a service starts, by the name that Windows takes. */
export const START_MODES: Record<string, string> = { auto: "Automatic", "delayed-auto": "Automatic, delayed", demand: "Manual", disabled: "Disabled" };
export const startMode = ({ mode, delayed }: Service) => (mode === "Auto" ? (delayed ? "delayed-auto" : "auto") : mode === "Manual" ? "demand" : mode === "Disabled" ? "disabled" : "");

/** Memory comes in powers of two, unlike files. */
export const formatMemory = (bytes: number) => (bytes >= 2 ** 30 ? `${+(bytes / 2 ** 30).toFixed(1)} GB` : `${Math.round(bytes / 2 ** 20)} MB`);

export function formatUptime(seconds: number) {
  if (seconds < 60) return seconds > 0 ? "under a minute" : "";
  const [days, hours, minutes] = [Math.floor(seconds / 86400), Math.floor(seconds / 3600) % 24, Math.floor(seconds / 60) % 60];
  return days ? `${days} d ${hours} h` : hours ? `${hours} h ${minutes} min` : `${minutes} min`;
}

/** What a services, Hyper-V or events tab knows, and its questions that haven't been answered. */
export class Manager {
  items: Item[] | null = null;
  /** Why the list couldn't be read. */
  error: string | null = null;
  focus = () => {};
  #listeners = new Set<() => void>();
  #version = 0;
  #waiting = new Map<number, (answer: Answer) => void>();
  // Another window may have asked the same session before.
  #next = Math.floor(Math.random() * 2 ** 40);

  constructor(private send: (request: string) => void) {}

  subscribe = (listener: () => void) => {
    this.#listeners.add(listener);
    return () => void this.#listeners.delete(listener);
  };
  version = () => this.#version;
  #tell() {
    this.#version++;
    this.#listeners.forEach((listener) => listener());
  }

  ask(action: string, id = "", value = "") {
    const request = this.#next++;
    return new Promise<Answer>((resolve) => {
      this.#waiting.set(request, resolve);
      this.send(JSON.stringify({ request, action, id, value }));
    });
  }
  async refresh() {
    const { error } = await this.ask("list");
    this.error = error ?? null;
    this.#tell();
  }
  receive(data: Uint8Array) {
    const { request, answer } = JSON.parse(new TextDecoder().decode(data)) as { request: number; answer: Answer };
    if (answer.items) {
      this.items = answer.items.sort((a, b) => a.name.localeCompare(b.name, undefined, { numeric: true }));
      this.error = null;
      this.#tell();
    }
    this.#waiting.get(request)?.(answer);
    this.#waiting.delete(request);
  }
  /** Nobody answers any more. */
  drop() {
    for (const resolve of this.#waiting.values()) resolve({ error: "The connection ended before it answered. Check whether it was done." });
    this.#waiting.clear();
  }
}
