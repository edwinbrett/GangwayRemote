import { useEffect, useLayoutEffect, useRef, useState } from "react";
import * as api from "./api";
import { isCovered, onOverlays } from "./overlays";
import { PromptDialog } from "./PromptDialog";
import type { Handle } from "./SessionView";

interface Props {
  node: api.Node;
  /** Takes over a page from another window instead of opening one. */
  resume?: api.Resume;
  /** On screen: the front tab of its pane. */
  visible: boolean;
  /** A tab is being dragged, which has to be seen over the page. */
  dragging: boolean;
  /** In the pane being used. */
  focused: boolean;
  onState: (state: api.Status["state"]) => void;
  onFocus: () => void;
  onHandle: (handle: Handle | null) => void;
  /** The page wants to open another one. */
  onOpen: (url: string) => void;
  style: React.CSSProperties;
}

/** One tab with a web page. Trying again remounts the inner view with a new session id. */
export function WebPage({ style, ...props }: Props) {
  const [attempt, setAttempt] = useState(0);
  return (
    <div className="session web" hidden={!props.visible} style={style} onPointerDownCapture={props.onFocus}>
      <Page key={attempt} {...props} resume={attempt ? undefined : props.resume} onRetry={() => setAttempt((n) => n + 1)} />
    </div>
  );
}

const NOTHING: Omit<api.Status, "state"> = { message: "", error: null, waiting: null, prompts: [], transfers: [], tunnels: [] };

function Page({ node, resume, visible, dragging, focused, onState, onFocus, onHandle, onOpen, onRetry }: Omit<Props, "style"> & { onRetry: () => void }) {
  const bar = useRef<HTMLFormElement>(null);
  const surface = useRef<HTMLDivElement>(null);
  const id = useRef(resume?.sessionId ?? "");
  const [opened, setOpened] = useState<{ url: string; fills: boolean } | null>(null);
  const [error, setError] = useState(resume?.status.error ?? null);
  const [typed, setTyped] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [filling, setFilling] = useState(false);
  const [message, setMessage] = useState<{ text: string; bad: boolean } | null>(null);
  const [prompts, setPrompts] = useState<{ id: string; prompt: api.Prompt }[]>([]);
  const asked = useRef(prompts);
  asked.current = prompts;
  /** What the listeners below go by. */
  const now = useRef({ shown: false, focused, open: false, onOpen, onFocus });
  now.current = { ...now.current, shown: visible && !dragging, focused, onOpen, onFocus };
  const sent = useRef("");

  /** Keeps the page, which isn't part of this document, where its tab is. */
  const place = () => {
    const area = surface.current!.getBoundingClientRect();
    const { x, y, width, height } = area;
    return { x, y, width, height, visible: now.current.shown && width > 0 && height > 0 && !isCovered(area) };
  };
  const sync = () => {
    // Its size is reported once more when the tab closes.
    if (!now.current.open || !surface.current) return;
    const next = place();
    // Pages count in the screen's own pixels, so another scaling moves them too.
    const key = next.visible ? JSON.stringify([next, window.devicePixelRatio]) : "hidden";
    if (key === sent.current) return;
    sent.current = key;
    api.webPlace(id.current, next);
  };
  useLayoutEffect(sync);

  const focusPage = () => {
    // Otherwise it would get the keyboard back when the window does.
    (document.activeElement as HTMLElement | null)?.blur();
    if (now.current.open && place().visible) api.webGo(id.current, "focus");
  };

  useEffect(() => {
    const session = (id.current ||= crypto.randomUUID());
    let disposed = false;
    let released = false;
    const onEvent = (event: api.WebEvent) => {
      if (disposed) return;
      switch (event.type) {
        case "loading":
          setMessage(null);
          return setLoading(true);
        case "loaded":
          setLoading(false);
          setTyped(null);
          return setOpened((old) => old && { ...old, url: event.url });
        case "focus":
          return now.current.onFocus();
        case "open":
          return now.current.onOpen(event.url);
      }
    };
    // While it signs in to a jump host.
    const onSession = (event: api.SessionEvent) => {
      if (event.type === "prompt") {
        if (disposed) api.answerPrompt(event.id, null);
        else setPrompts((old) => [...old, { id: event.id, prompt: event.prompt }]);
      }
      if (event.type === "status" && !disposed && !now.current.open) setMessage({ text: event.message, bad: false });
    };
    const start = async () => {
      if (resume?.status.state === "closed") return;
      const result = resume ? await api.webAttach(session, onEvent) : await api.webOpen(session, node, place(), onEvent, onSession);
      if (!result) throw "The page closed while it was moving.";
      if (disposed) return;
      now.current.open = true;
      setMessage(null);
      setOpened(result);
      // One that moved here has probably loaded long ago.
      if (resume) setLoading(false);
      onState("connected");
    };
    let state: api.Status["state"] = resume?.status.state === "closed" ? "closed" : "connected";
    let failure = resume?.status.error ?? null;
    const started = start().catch((e) => {
      state = "closed";
      failure = String(e);
      if (disposed) return;
      setMessage(null);
      setError(failure);
      onState("closed");
    });
    onHandle({
      focus: focusPage,
      run: () => {},
      sendBreak: () => {},
      type: () => {},
      release: async () => {
        await started;
        released = true;
        return { sessionId: session, status: { ...NOTHING, state, error: failure }, screen: null };
      },
    });

    const observer = new ResizeObserver(sync);
    observer.observe(surface.current!);
    const unlisten = onOverlays(sync);
    let density = window.matchMedia(`(resolution: ${window.devicePixelRatio}dppx)`);
    const onDensity = () => {
      density.removeEventListener("change", onDensity);
      density = window.matchMedia(`(resolution: ${window.devicePixelRatio}dppx)`);
      density.addEventListener("change", onDensity);
      sync();
    };
    density.addEventListener("change", onDensity);
    // Coming back to the window gives this document the keyboard, even if the page had it.
    const back = () => {
      window.setTimeout(() => {
        if (!disposed && now.current.focused && document.hasFocus() && document.activeElement === document.body) focusPage();
      }, 100);
    };
    window.addEventListener("focus", back);
    return () => {
      disposed = true;
      onHandle(null);
      observer.disconnect();
      unlisten();
      density.removeEventListener("change", onDensity);
      window.removeEventListener("focus", back);
      for (const { id } of asked.current) api.answerPrompt(id, null);
      // Not before it is open, or it would stay.
      started.then(() => released || api.webClose(session));
    };
    // A page belongs to the connection it was opened with.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const isOpen = !!opened;
  useEffect(() => {
    if (!focused || !isOpen || prompts.length) return;
    // A click in the bar brought the focus here, and is about to put it there.
    const timer = window.setTimeout(() => {
      if (!bar.current?.contains(document.activeElement)) focusPage();
    }, 50);
    return () => window.clearTimeout(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [focused, isOpen, prompts.length]);

  const go = async (action: api.WebAction) => {
    setMessage(null);
    try {
      await api.webGo(id.current, action);
      focusPage();
    } catch (e) {
      setMessage({ text: String(e), bad: true });
    }
  };
  const fill = async () => {
    setFilling(true);
    setMessage(null);
    try {
      const text = await api.webFill(id.current, node, (event) => {
        if (event.type === "status") setMessage({ text: event.message, bad: false });
        if (event.type === "prompt") setPrompts((old) => [...old, { id: event.id, prompt: event.prompt }]);
      });
      setMessage({ text, bad: false });
      focusPage();
    } catch (e) {
      setMessage({ text: String(e), bad: true });
    } finally {
      setFilling(false);
    }
  };

  const prompt = prompts[0];
  return (
    <>
      <form
        ref={bar}
        className="address"
        onSubmit={(e) => {
          e.preventDefault();
          if (typed?.trim()) go({ to: typed });
        }}
      >
        <button type="button" className="icon" aria-label="Back" title="Back" disabled={!opened} onClick={() => go("back")}>
          <Arrow path="M12.5 4 6.5 10l6 6" />
        </button>
        <button type="button" className="icon" aria-label="Forward" title="Forward" disabled={!opened} onClick={() => go("forward")}>
          <Arrow path="m7.5 4 6 6-6 6" />
        </button>
        <button type="button" className="icon" aria-label="Reload" title="Reload" disabled={!opened} onClick={() => go("reload")}>
          <Arrow path="M15.5 8.5A6 6 0 1 0 16 11M16 4v4.5h-4.5" />
        </button>
        <input
          aria-label="Address of this page"
          spellCheck={false}
          disabled={!opened}
          value={typed ?? opened?.url ?? node.host}
          onFocus={(e) => e.target.select()}
          onChange={(e) => setTyped(e.target.value)}
          onKeyDown={(e) => e.key === "Escape" && setTyped(null)}
        />
        {opened?.fills && (
          <button type="button" className="fill" disabled={filling} title="Put the saved user name and password into this page" onClick={fill}>
            {filling ? "Filling in…" : "Fill sign-in"}
          </button>
        )}
      </form>
      {message && (
        <p className={`message ${message.bad ? "warning" : "muted"}`} role="status">
          {message.text}
        </p>
      )}
      <div ref={surface} className="page" aria-busy={loading && !error} />
      {error !== null && (
        <div className="notice closed" role="status">
          <p>{error}</p>
          <button className="primary" onClick={onRetry}>
            Try again
          </button>
        </div>
      )}
      {prompt && focused && (
        <PromptDialog
          key={prompt.id}
          prompt={prompt.prompt}
          onAnswer={(answer) => {
            api.answerPrompt(prompt.id, answer);
            setPrompts((old) => old.slice(1));
          }}
        />
      )}
    </>
  );
}

const Arrow = ({ path }: { path: string }) => (
  <svg viewBox="0 0 20 20" width="16" height="16" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
    <path d={path} />
  </svg>
);
