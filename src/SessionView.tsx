import { FitAddon } from "@xterm/addon-fit";
import { Terminal } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";
import { useEffect, useRef, useState } from "react";
import * as api from "./api";
import { PromptDialog } from "./PromptDialog";
import { SCANCODES } from "./scancodes";

export type SessionState = "connecting" | "connected" | "closed";

interface Props {
  node: api.Node;
  active: boolean;
  onState: (state: SessionState) => void;
}

interface Pending {
  id: string;
  prompt: api.Prompt;
}

/** One tab. Reconnecting remounts the inner view with a new session id. */
export function SessionView({ node, active, onState }: Props) {
  const [attempt, setAttempt] = useState(0);
  return (
    <div className="session" hidden={!active}>
      <Attempt key={attempt} node={node} active={active} onState={onState} onRetry={() => setAttempt((n) => n + 1)} />
    </div>
  );
}

function Attempt({ node, active, onState, onRetry }: Props & { onRetry: () => void }) {
  const [state, setState] = useState<SessionState>("connecting");
  const [message, setMessage] = useState("Connecting…");
  const [error, setError] = useState<string | null>(null);
  const [prompts, setPrompts] = useState<Pending[]>([]);
  const surface = useRef<HTMLDivElement>(null);
  const focus = useRef<() => void>(() => {});

  useEffect(() => {
    const id = crypto.randomUUID();
    let disposed = false;
    const update = (next: SessionState) => {
      setState(next);
      onState(next);
    };
    update("connecting");

    const start = node.kind === "rdp" ? startDesktop : startTerminal;
    const view = start(surface.current!, id);
    focus.current = view.focus;

    const onEvent = (event: api.SessionEvent) => {
      if (disposed) return;
      switch (event.type) {
        case "status":
          return setMessage(event.message);
        case "connected":
          update("connected");
          return view.focus();
        case "prompt":
          return setPrompts((all) => [...all, { id: event.id, prompt: event.prompt }]);
        case "closed":
          setPrompts([]);
          setError(event.error);
          return update("closed");
      }
    };
    const { width, height, scale } = view.size();
    api
      .openSession(id, node.id, width, height, scale, onEvent, (data) => !disposed && view.data(data))
      .catch((e) => onEvent({ type: "closed", error: String(e) }));

    return () => {
      disposed = true;
      api.closeSession(id);
      view.dispose();
    };
    // A session belongs to the connection it was opened with. Later edits apply on reconnect.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    if (active && state === "connected" && prompts.length === 0) focus.current();
  }, [active, state, prompts.length]);

  const prompt = prompts[0];
  const answer = (value: api.Answer) => {
    api.answerPrompt(prompt.id, value);
    setPrompts((all) => all.slice(1));
  };

  return (
    <>
      <div ref={surface} className={`surface ${node.kind === "rdp" ? "desktop" : "terminal"}`} />
      {state !== "connected" && (
        <div className={`notice ${state}`} role="status">
          {state === "connecting" ? (
            <p>{message}</p>
          ) : (
            <>
              <p>{error ?? "Session ended."}</p>
              <button className="primary" onClick={onRetry}>
                Reconnect
              </button>
            </>
          )}
        </div>
      )}
      {prompt && active && <PromptDialog key={prompt.id} host={node.name || node.host} prompt={prompt.prompt} onAnswer={answer} />}
    </>
  );
}

interface View {
  /** Columns and rows, or pixels and the display's scaling in percent. */
  size: () => { width: number; height: number; scale: number };
  data: (data: Uint8Array) => void;
  focus: () => void;
  dispose: () => void;
}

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

function startTerminal(element: HTMLElement, id: string): View {
  const terminal = new Terminal({
    fontFamily: '"Cascadia Mono", Menlo, "DejaVu Sans Mono", Consolas, monospace',
    fontSize: 14,
    scrollback: 10000,
    theme: { background: "#11161d", foreground: "#dee5ee", cursor: "#5aa2ff", selectionBackground: "#1d4680" },
  });
  const fit = new FitAddon();
  terminal.loadAddon(fit);
  terminal.open(element);
  fit.fit();
  terminal.onData((data) => api.sessionInput(id, data));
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
  const unwatch = watchSize(element, 50, () => fit.fit());
  return {
    size: () => ({ width: terminal.cols, height: terminal.rows, scale: 100 }),
    data: (data) => terminal.write(data, () => api.sessionAck(id, data.length)),
    focus: () => terminal.focus(),
    dispose: () => {
      unwatch();
      terminal.dispose();
    },
  };
}

function startDesktop(element: HTMLElement, id: string): View {
  const canvas = document.createElement("canvas");
  canvas.tabIndex = 0;
  // Invisible until the server says how big the desktop is.
  canvas.width = canvas.height = 0;
  element.append(canvas);
  const context = canvas.getContext("2d", { alpha: false })!;
  const send = (input: api.RdpInput) => void api.sessionRdpInput(id, input);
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
  const key = (down: boolean) => (event: KeyboardEvent) => {
    const scancode = SCANCODES[event.code];
    if (scancode === undefined) return;
    event.preventDefault();
    event.stopPropagation();
    send({ type: "key", scancode, down });
  };
  canvas.addEventListener("keydown", key(true));
  canvas.addEventListener("keyup", key(false));
  // Otherwise Alt+Tab leaves Alt held down on the server.
  canvas.addEventListener("blur", () => send({ type: "releaseAll" }));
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

  // See `session/rdp.rs` for the format.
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
        default:
          canvas.style.cursor = words[0] === 2 ? "none" : "default";
      }
    },
    focus: () => canvas.focus(),
    dispose: () => {
      unwatch();
      observer.disconnect();
      density.removeEventListener("change", onDensity);
      cancelAnimationFrame(frame);
      canvas.remove();
    },
  };
}
