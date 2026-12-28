import { useEffect, useRef, useState, type ReactNode } from "react";
import type { Answer, Prompt } from "./api";
import { useOverlay } from "./overlays";

export function Dialog({ title, onCancel, onSubmit, children }: {
  title: string;
  onCancel: () => void;
  onSubmit: () => void;
  children: ReactNode;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  useOverlay(ref);
  useEffect(() => {
    const dialog = ref.current!;
    dialog.showModal();
    return () => dialog.close();
  }, []);
  return (
    <dialog
      ref={ref}
      aria-label={title}
      onCancel={(event) => {
        event.preventDefault();
        onCancel();
      }}
    >
      <form
        onSubmit={(event) => {
          event.preventDefault();
          onSubmit();
        }}
      >
        <h2>{title}</h2>
        {children}
      </form>
    </dialog>
  );
}

export function PromptDialog({ prompt, onAnswer }: {
  prompt: Prompt;
  onAnswer: (answer: Answer) => void;
}) {
  const [text, setText] = useState("");
  if (prompt.kind === "trust") {
    return (
      <Dialog title={prompt.title} onCancel={() => onAnswer({ confirm: false })} onSubmit={() => onAnswer({ confirm: true })}>
        <p className={prompt.changed ? "warning" : undefined}>{prompt.message}</p>
        <p>Check that this fingerprint matches the server's:</p>
        <code className="fingerprint">{prompt.fingerprint}</code>
        <footer>
          <button type="button" autoFocus onClick={() => onAnswer({ confirm: false })}>
            Don't connect
          </button>
          <button className={prompt.changed ? "danger" : "primary"}>{prompt.changed ? "Trust new identity" : "Trust and connect"}</button>
        </footer>
      </Dialog>
    );
  }
  if (prompt.kind === "confirm") {
    return (
      <Dialog title={prompt.title} onCancel={() => onAnswer({ confirm: false })} onSubmit={() => onAnswer({ confirm: true })}>
        <p>{prompt.message}</p>
        <footer>
          <button type="button" autoFocus onClick={() => onAnswer({ confirm: false })}>
            {prompt.no}
          </button>
          <button className="primary">{prompt.yes}</button>
        </footer>
      </Dialog>
    );
  }
  return (
    <Dialog title={prompt.title} onCancel={() => onAnswer(null)} onSubmit={() => onAnswer({ text })}>
      <label>
        {prompt.label}
        <input autoFocus autoComplete="off" spellCheck={false} type={prompt.secret ? "password" : "text"} value={text} onChange={(e) => setText(e.target.value)} />
      </label>
      <footer>
        <button type="button" onClick={() => onAnswer(null)}>
          Cancel
        </button>
        <button className="primary">Continue</button>
      </footer>
    </Dialog>
  );
}
