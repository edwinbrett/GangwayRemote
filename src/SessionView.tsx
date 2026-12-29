import { FitAddon } from "@xterm/addon-fit";
import { SerializeAddon } from "@xterm/addon-serialize";
import { Terminal } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";
import { useEffect, useRef, useState } from "react";
import * as api from "./api";
import { onAppearance, terminalTheme } from "./appearance";
import { inputFor, isTyped } from "./broadcast";
import { EventsPanel } from "./EventsPanel";
import { FilePanel } from "./FilePanel";
import { Manager } from "./manage";
import { ManagePanel } from "./ManagePanel";
import { PromptDialog } from "./PromptDialog";
import { keyboard } from "./keysyms";
import { SCANCODES } from "./scancodes";
import { startSpeaker } from "./speaker";

export interface Handle {
  focus: () => void;
  /** Lets go of the session without ending it, so that another window can take it. */
  release: () => Promise<api.Resume>;
  /** Types commands into the terminal, if it is connected. */
  run: (command: string) => void;
  /** Sends a break, for serial lines. */
  sendBreak: () => void;
  /** Takes input that was typed in another terminal, if it is connected. */
  type: (data: string) => void;
}

/** A new session gets a command once its output has been quiet this long, or after the limit. */
const QUIET = 300;
const QUIET_LIMIT = 5000;

interface Props {
  node: api.Node;
  /** Continues a session from another window instead of starting one. */
  resume?: api.Resume;
  /** To run once, as soon as the session is ready. */
  command?: string;
  /** Shares its input with other sessions, which has to be plain to see. */
  broadcast: boolean;
  /** On screen: the front tab of its pane. */
  visible: boolean;
  /** In the pane being used. Only this one takes the keyboard and shows dialogs. */
  focused: boolean;
  onState: (state: api.Status["state"]) => void;
  onFocus: () => void;
  /** Something was typed or pasted here, and has been sent. */
  onTyped: (data: string) => void;
  onHandle: (handle: Handle | null) => void;
  onTunnels: (tunnels: api.OpenTunnel[]) => void;
  files: api.FilesView;
  onFiles: (files: api.FilesView) => void;
  style: React.CSSProperties;
}

/** One tab. Reconnecting remounts the inner view with a new session id. */
export function SessionView({ style, ...props }: Props) {
  const [attempt, setAttempt] = useState(0);
  // Outlives an attempt, so that a failed sign-in doesn't lose it and a reconnect doesn't repeat it.
  const pending = useRef(props.resume ? props.resume.command : props.command);
  return (
    <div className="session" hidden={!props.visible} data-files={props.files.open} data-broadcast={props.broadcast} style={style} onPointerDownCapture={props.onFocus}>
      <Attempt key={attempt} {...props} pending={pending} resume={attempt ? undefined : props.resume} onRetry={() => setAttempt((n) => n + 1)} />
    </div>
  );
}

const STARTING: api.Status = { state: "connecting", message: "Connecting…", error: null, waiting: null, prompts: [], transfers: [], tunnels: [] };

/** Without a connection nothing is under way. */
const ended = (transfers: api.Transfer[]) =>
  transfers.map((t) => (api.underWay(t) ? { ...t, state: "failed" as const, error: "The connection ended." } : t));

function Attempt({ node, resume, pending, visible, focused, files, onFiles, onState, onFocus, onTyped, onHandle, onTunnels, onRetry }: Omit<Props, "style" | "command" | "broadcast"> & { pending: React.RefObject<string | undefined>; onRetry: () => void }) {
  const [status, setStatus] = useState(resume?.status ?? STARTING);
  // The same, but never behind, for handing over.
  const latest = useRef(status);
  const surface = useRef<HTMLDivElement>(null);
  const focus = useRef<() => void>(() => {});
  const session = useRef(resume?.sessionId ?? "");
  const [manager] = useState(() => (api.isManaged(node.kind) && node.kind !== "powershell" ? new Manager((request) => api.sessionInput(session.current, request)) : null));
  const update = (change: Partial<api.Status>) => {
    latest.current = { ...latest.current, ...change };
    setStatus(latest.current);
    if (change.state) onState(change.state);
    if (change.tunnels) onTunnels(change.tunnels);
  };

  useEffect(() => {
    const id = (session.current ||= crypto.randomUUID());
    const got = { events: 0, data: 0 };
    let disposed = false;
    let released = false;
    let leaving = false;
    let heard = 0;
    let settling = 0;
    update({ state: latest.current.state, tunnels: latest.current.tunnels });

    const view = manager ? startManager(manager) : api.isDesktop(node.kind) ? startDesktop(surface.current!, id, node.kind === "vnc") : startTerminal(surface.current!, id, onTyped);
    focus.current = view.focus;
    view.enable(latest.current.state === "connected");

    /** Runs what is pending once the shell looks ready for it. */
    const runPending = () => {
      window.clearInterval(settling);
      if (!pending.current) return;
      const since = (heard = Date.now());
      settling = window.setInterval(() => {
        if (Date.now() - heard < QUIET && Date.now() - since < QUIET_LIMIT) return;
        window.clearInterval(settling);
        const command = pending.current;
        if (!command || leaving || latest.current.state !== "connected") return;
        pending.current = undefined;
        view.run(command);
      }, 50);
    };

    const onEvent = (event: api.SessionEvent) => {
      got.events++;
      if (disposed) return;
      switch (event.type) {
        case "status":
          return update({ message: event.message, waiting: null });
        case "connected":
          view.enable(true);
          update({ state: "connected", waiting: null });
          return runPending();
        case "waiting":
          view.enable(false);
          return update({ state: "connecting", prompts: [], tunnels: [], transfers: ended(latest.current.transfers), waiting: { error: event.error, until: Date.now() + event.seconds * 1000 } });
        case "prompt":
          return update({ prompts: [...latest.current.prompts, { id: event.id, prompt: event.prompt }] });
        case "transfer": {
          const { type, ...transfer } = event;
          const old = latest.current.transfers;
          const known = old.some((t) => t.id === transfer.id);
          return update({ transfers: known ? old.map((t) => (t.id === transfer.id ? transfer : t)) : [...old, transfer] });
        }
        case "tunnels":
          return update({ tunnels: event.tunnels });
        case "closed":
          view.enable(false);
          return update({ state: "closed", error: event.error, waiting: null, prompts: [], tunnels: [], transfers: ended(latest.current.transfers) });
      }
    };
    const onData = (data: Uint8Array) => {
      got.data++;
      heard = Date.now();
      if (!disposed) view.data(data);
    };
    const start = async () => {
      if (!resume) {
        const { width, height, scale } = view.size();
        return api.openSession(id, node, width, height, scale, onEvent, onData);
      }
      if (resume.screen) await view.restore(resume.screen);
      if (disposed) return;
      if (resume.status.state === "closed") return api.closeSession(id);
      if (!(await api.attachSession(id, onEvent, onData))) throw "The session ended while it was moving.";
      // This window is probably another size.
      const { width, height, scale } = view.size();
      await api.sessionResize(id, width, height, scale);
      if (latest.current.state === "connected") runPending();
    };
    const started = start().catch((e) => {
      update({ state: "closed", error: String(e), waiting: null, prompts: [] });
    });

    onHandle({
      focus: view.focus,
      run: (command) => {
        if (latest.current.state === "connected" && !leaving) view.run(command);
      },
      sendBreak: () => {
        if (latest.current.state === "connected") api.sessionBreak(id);
      },
      type: (data) => {
        if (latest.current.state === "connected" && !leaving) view.type(data);
      },
      release: async () => {
        leaving = true;
        await started;
        const sent = latest.current.state === "closed" ? null : await api.holdSession(id);
        // Output already on its way has to land before the contents are copied.
        const arrived = () => (sent ? got.events >= sent.events && got.data >= sent.data : latest.current.state === "closed");
        for (const end = Date.now() + 3000; !arrived() && Date.now() < end; ) await new Promise((r) => setTimeout(r, 5));
        const screen = await view.contents();
        released = true;
        return { sessionId: id, status: latest.current, screen, command: pending.current };
      },
    });
    return () => {
      disposed = true;
      window.clearInterval(settling);
      onHandle(null);
      if (!released) api.closeSession(id);
      view.dispose();
    };
    // A session belongs to the connection it was opened with. Later edits apply on reconnect.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const { state, message, error, waiting, prompts, transfers } = status;
  useEffect(() => {
    if (focused && state === "connected" && prompts.length === 0) focus.current();
  }, [focused, state, prompts.length]);

  const prompt = prompts[0];
  const answer = (value: api.Answer) => {
    api.answerPrompt(prompt.id, value);
    update({ prompts: latest.current.prompts.slice(1) });
  };

  return (
    <>
      {manager && node.kind === "events" ? (
        <EventsPanel manager={manager} connected={state === "connected"} />
      ) : manager ? (
        <ManagePanel kind={node.kind} manager={manager} connected={state === "connected"} visible={visible} />
      ) : (
        <div ref={surface} className={`surface ${api.isDesktop(node.kind) ? "desktop" : "terminal"}`} />
      )}
      {files.open && (
        <FilePanel
          session={session.current}
          connected={state === "connected"}
          visible={visible}
          path={files.path}
          onPath={(path) => onFiles({ open: true, path })}
          transfers={transfers}
          onDismiss={(ids) => update({ transfers: latest.current.transfers.filter((t) => !ids.includes(t.id)) })}
        />
      )}
      {state !== "connected" && (
        <div className={`notice ${state}`} role="status">
          {state === "closed" ? (
            <>
              <p>{error ?? "Session ended."}</p>
              <button className="primary" onClick={onRetry}>
                Reconnect
              </button>
            </>
          ) : waiting ? (
            <>
              <p>
                {waiting.error} <Countdown until={waiting.until} />
              </p>
              <button className="primary" onClick={() => api.retrySession(session.current)}>
                Reconnect now
              </button>
              <button onClick={() => api.closeSession(session.current)}>Stop</button>
            </>
          ) : prompt && !focused ? (
            <>
              <p>{prompt.prompt.title}</p>
              <button className="primary" onClick={onFocus}>
                Answer
              </button>
            </>
          ) : (
            <p>{message}</p>
          )}
        </div>
      )}
      {prompt && focused && <PromptDialog key={prompt.id} prompt={prompt.prompt} onAnswer={answer} />}
    </>
  );
}

function Countdown({ until }: { until: number }) {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 250);
    return () => window.clearInterval(timer);
  }, []);
  // Hidden from screen readers, which would otherwise read out every second.
  return (
    <>
      Reconnecting<span aria-hidden="true"> in {Math.max(0, Math.ceil((until - now) / 1000))} s</span>.
    </>
  );
}

interface View {
  /** Columns and rows, or pixels and the display's scaling in percent. */
  size: () => { width: number; height: number; scale: number };
  data: (data: Uint8Array) => void;
  focus: () => void;
  /** Types commands and presses Enter. */
  run: (command: string) => void;
  /** Sends input typed elsewhere. */
  type: (data: string) => void;
  /** Off while there is no connection, so that nothing typed reaches the next one. */
  enable: (on: boolean) => void;
  contents: () => Promise<api.Resume["screen"]>;
  restore: (screen: NonNullable<api.Resume["screen"]>) => Promise<void>;
  dispose: () => void;
}

/** The panel shows it. There is nothing to draw or type here. */
const startManager = (manager: Manager): View => ({
  size: () => ({ width: 80, height: 24, scale: 100 }),
  data: (data) => manager.receive(data),
  focus: () => manager.focus(),
  run: () => {},
  type: () => {},
  enable: (on) => void (on || manager.drop()),
  contents: async () => null,
  restore: async () => {},
  dispose: () => manager.drop(),
});

/** Calls back when the element settles at a new, visible size. */
function watchSize(element: HTMLElement, delay: number, callback: () => void) {
  let timer = 0;
  const observer = new ResizeObserver(() => {
    window.clearTimeout(timer);
    // Hidden tabs measure zero and must not resize the remote side.
    if (element.clientWidth > 0) timer = window.setTimeout(callback, delay);
  });
  observer.observe(element);
  return () => {
    window.clearTimeout(timer);
    observer.disconnect();
  };
}

function startTerminal(element: HTMLElement, id: string, onTyped: (data: string) => void): View {
  const terminal = new Terminal({
    // The Nerd Fonts only fill in the symbols that some prompts use.
    fontFamily: '"Cascadia Mono", Menlo, "DejaVu Sans Mono", Consolas, "Symbols Nerd Font Mono", "MesloLGM Nerd Font Mono", "MesloLGS Nerd Font Mono", "MesloLGS NF", "CaskaydiaMono Nerd Font Mono", "CaskaydiaCove Nerd Font Mono", monospace',
    fontSize: 14,
    scrollback: 10000,
    // On by default on macOS, where it would get in the way of pasting.
    rightClickSelectsWord: false,
    ...terminalTheme(element),
  });
  const fit = new FitAddon();
  const serialize = new SerializeAddon();
  terminal.loadAddon(fit);
  terminal.loadAddon(serialize);
  terminal.open(element);
  fit.fit();
  let running = false;
  terminal.onData((data) => {
    api.sessionInput(id, data);
    if (!running && isTyped(data)) onTyped(data);
  });
  // Mouse reports in the original format.
  terminal.onBinary((data) => api.sessionInputBytes(id, data));
  terminal.onResize(({ cols, rows }) => api.sessionResize(id, cols, rows));
  terminal.attachCustomKeyEventHandler((event) => {
    // Ctrl+C copies only when text is selected. Paste is left to the browser.
    if (event.type === "keydown" && event.ctrlKey && event.code === "KeyC" && terminal.hasSelection()) {
      navigator.clipboard.writeText(terminal.getSelection());
      terminal.clearSelection();
      return false;
    }
    return !(event.ctrlKey && event.code === "KeyV");
  });
  element.addEventListener("contextmenu", async (event) => {
    event.preventDefault();
    // Programs that use the mouse get the click themselves. Shift pastes even then.
    if (terminal.modes.mouseTrackingMode !== "none" && !event.shiftKey) return;
    const text = await api.clipboardText();
    if (text) terminal.paste(text);
    terminal.focus();
  });
  const unwatch = watchSize(element, 50, () => fit.fit());
  const unstyle = onAppearance(() => Object.assign(terminal.options, terminalTheme(element)));
  return {
    size: () => ({ width: terminal.cols, height: terminal.rows, scale: 100 }),
    data: (data) => terminal.write(data, () => api.sessionAck(id, data.length)),
    focus: () => terminal.focus(),
    run: (command) => {
      // As a paste, so that a shell that supports it takes several lines as one, and a password
      // prompt from the first can't swallow the rest.
      // Whoever runs it decides where else it runs.
      running = true;
      terminal.paste(command.trimEnd());
      running = false;
      api.sessionInput(id, "\r");
    },
    type: (data) => {
      api.sessionInput(id, inputFor(data, terminal.modes));
      terminal.scrollToBottom();
    },
    enable: (on) => void (terminal.options.disableStdin = !on),
    contents: async () => {
      // Wait for everything already handed to the terminal.
      await new Promise<void>((done) => terminal.write("", done));
      return { cols: terminal.cols, rows: terminal.rows, text: serialize.serialize() };
    },
    restore: async ({ cols, rows, text }) => {
      // Lines were wrapped for the old size.
      terminal.resize(cols, rows);
      await new Promise<void>((done) => terminal.write(text, done));
      fit.fit();
    },
    dispose: () => {
      unwatch();
      unstyle();
      terminal.dispose();
    },
  };
}

/** `symbols`: send what keys type instead of which keys they are. */
function startDesktop(element: HTMLElement, id: string, symbols: boolean): View {
  const canvas = document.createElement("canvas");
  canvas.tabIndex = 0;
  // Invisible until the server says how big the desktop is.
  canvas.width = canvas.height = 0;
  element.append(canvas);
  const context = canvas.getContext("2d", { alpha: false })!;
  let enabled = false;
  const send = (input: api.DesktopInput) => void (enabled && api.sessionDesktopInput(id, input));
  // Ask for the display's real pixels. Otherwise a scaled display stretches the picture.
  const size = () => {
    const ratio = window.devicePixelRatio;
    const pixels = (length: number) => Math.max(Math.round(length * ratio), 200);
    return { width: pixels(element.clientWidth), height: pixels(element.clientHeight), scale: Math.min(500, Math.max(100, Math.round(ratio * 100))) };
  };
  /** One desktop pixel per screen pixel, or smaller if it doesn't fit. */
  const layout = () => {
    if (!canvas.width || !element.clientWidth) return;
    const shown = Math.min(1 / window.devicePixelRatio, element.clientWidth / canvas.width, element.clientHeight / canvas.height);
    // Rounding to an even width must not blur the whole picture.
    const exact = shown * window.devicePixelRatio > 0.995 ? 1 / window.devicePixelRatio : shown;
    canvas.style.width = `${canvas.width * exact}px`;
    canvas.style.height = `${canvas.height * exact}px`;
  };

  const position = (event: MouseEvent) => {
    const box = canvas.getBoundingClientRect();
    const scale = (offset: number, shown: number, real: number) =>
      Math.min(real - 1, Math.max(0, Math.floor((offset / shown) * real)));
    return {
      x: scale(event.clientX - box.left, box.width, canvas.width),
      y: scale(event.clientY - box.top, box.height, canvas.height),
    };
  };

  // At most one move per frame, so fast mice don't flood the connection.
  let move: { x: number; y: number } | null = null;
  let frame = 0;
  canvas.addEventListener("pointermove", (event) => {
    move = position(event);
    frame ||= requestAnimationFrame(() => {
      frame = 0;
      if (move) send({ type: "mouseMove", ...move });
      move = null;
    });
  });
  const button = (down: boolean) => (event: PointerEvent) => {
    event.preventDefault();
    if (down) {
      canvas.focus();
      canvas.setPointerCapture(event.pointerId);
    }
    move = null;
    send({ type: "mouseButton", button: event.button, down, ...position(event) });
  };
  canvas.addEventListener("pointerdown", button(true));
  canvas.addEventListener("pointerup", button(false));
  canvas.addEventListener("contextmenu", (event) => event.preventDefault());
  canvas.addEventListener(
    "wheel",
    (event) => {
      event.preventDefault();
      const units = (delta: number) => Math.max(-255, Math.min(255, Math.round(delta * 1.2)));
      if (event.deltaY) send({ type: "wheel", vertical: true, units: -units(event.deltaY) });
      if (event.deltaX) send({ type: "wheel", vertical: false, units: units(event.deltaX) });
    },
    { passive: false },
  );
  const keys = keyboard((keysym, down) => send({ type: "symbol", keysym, down }));
  const key = (down: boolean) => (event: KeyboardEvent) => {
    if (symbols) {
      event.preventDefault();
      event.stopPropagation();
      return keys.press(event, down);
    }
    const scancode = SCANCODES[event.code];
    if (scancode === undefined) return;
    event.preventDefault();
    event.stopPropagation();
    send({ type: "key", scancode, down });
  };
  canvas.addEventListener("keydown", key(true));
  canvas.addEventListener("keyup", key(false));
  // Otherwise Alt+Tab leaves Alt held down on the server.
  canvas.addEventListener("blur", () => {
    keys.clear();
    send({ type: "releaseAll" });
  });
  canvas.addEventListener("focus", () => send({ type: "focus" }));

  let requested = size();
  const resize = () => {
    const next = size();
    if (next.width === requested.width && next.height === requested.height && next.scale === requested.scale) return;
    requested = next;
    api.sessionResize(id, next.width, next.height, next.scale);
  };
  const unwatch = watchSize(element, 200, resize);
  const observer = new ResizeObserver(layout);
  observer.observe(element);
  // Moving to a display with other scaling needn't change the element's size.
  const rescale = () => {
    layout();
    if (element.clientWidth) resize();
  };
  let density = window.matchMedia(`(resolution: ${window.devicePixelRatio}dppx)`);
  const onDensity = () => {
    density.removeEventListener("change", onDensity);
    density = window.matchMedia(`(resolution: ${window.devicePixelRatio}dppx)`);
    density.addEventListener("change", onDensity);
    rescale();
  };
  density.addEventListener("change", onDensity);

  const speaker = startSpeaker();
  // See `session/picture.rs` for the format.
  const draw = (words: Uint16Array, bytes: ArrayBuffer) => {
    if (canvas.width !== words[2] || canvas.height !== words[3]) {
      canvas.width = words[2];
      canvas.height = words[3];
      layout();
    }
    for (let at = 8; at < bytes.byteLength; ) {
      const [x, y, width, height] = words.subarray(at / 2, at / 2 + 4);
      const length = width * height * 4;
      context.putImageData(new ImageData(new Uint8ClampedArray(bytes, at + 8, length), width, height), x, y);
      at += 8 + length;
    }
  };
  const pointer = (words: Uint16Array, bytes: ArrayBuffer) => {
    const [width, height, x, y] = words.subarray(2, 6);
    if (!width || !height) return "none";
    const image = document.createElement("canvas");
    image.width = width;
    image.height = height;
    image.getContext("2d")!.putImageData(new ImageData(new Uint8ClampedArray(bytes, 12, width * height * 4), width, height), 0, 0);
    const ratio = window.devicePixelRatio;
    return `image-set(url(${image.toDataURL()}) ${ratio}x) ${x / ratio} ${y / ratio}, default`;
  };

  return {
    size,
    data: (data) => {
      const bytes = data.buffer as ArrayBuffer;
      const words = new Uint16Array(bytes);
      switch (words[0]) {
        case 0:
          draw(words, bytes);
          return void api.sessionAck(id, data.length);
        case 1:
          return void (canvas.style.cursor = pointer(words, bytes));
        case 4:
          return speaker.play(words[2] + words[3] * 65536, words[4], new Int16Array(bytes, 12));
        default:
          canvas.style.cursor = words[0] === 2 ? "none" : "default";
      }
    },
    focus: () => canvas.focus(),
    run: () => {},
    type: () => {},
    enable: (on) => {
      enabled = on;
      // It may have had the focus all along, and the session has to know.
      if (on && document.activeElement === canvas) send({ type: "focus" });
    },
    contents: async () => null,
    restore: async () => {},
    dispose: () => {
      unwatch();
      observer.disconnect();
      density.removeEventListener("change", onDensity);
      cancelAnimationFrame(frame);
      speaker.stop();
      canvas.remove();
    },
  };
}
