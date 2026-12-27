import { useState } from "react";
import { Dialog } from "./PromptDialog";

export interface Choice {
  id: string;
  name: string;
  host: string;
  connected: boolean;
  /** On screen now, rather than behind another tab. */
  visible: boolean;
}

/** Chooses the sessions that get the same input. */
export function BroadcastDialog({ choices, onStart, onClose }: {
  choices: Choice[];
  onStart: (ids: string[]) => void;
  onClose: () => void;
}) {
  // Starts with what can be seen, so that nothing is typed out of sight without choosing it.
  const [chosen, setChosen] = useState(() => new Set(choices.filter((c) => c.visible).map((c) => c.id)));
  // A connection can drop while this is open.
  const ids = choices.filter((c) => c.connected && chosen.has(c.id)).map((c) => c.id);
  return (
    <Dialog title="Broadcast input" onCancel={onClose} onSubmit={() => onStart(ids)}>
      <p>Whatever you type or paste in one of these sessions goes to all of them, passwords included.</p>
      <ul className="tasks">
        {choices.map(({ id, name, host, connected, visible }) => (
          <li key={id}>
            <label className="check">
              <input
                type="checkbox"
                disabled={!connected}
                checked={connected && chosen.has(id)}
                onChange={(e) => {
                  const next = new Set(chosen);
                  if (e.target.checked) next.add(id);
                  else next.delete(id);
                  setChosen(next);
                }}
              />
              <span className="name">{name}</span>
              <span className="muted">{!connected ? "not connected" : visible ? host : `${host}, behind another tab`}</span>
            </label>
          </li>
        ))}
      </ul>
      <footer>
        <button type="button" onClick={() => setChosen(new Set(choices.map((c) => c.id)))}>
          Select all
        </button>
        <button type="button" onClick={onClose}>
          Cancel
        </button>
        <button className="primary" disabled={ids.length < 2}>
          Start
        </button>
      </footer>
    </Dialog>
  );
}
