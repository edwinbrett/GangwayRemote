import { useState } from "react";
import type { Task } from "./api";
import { Dialog } from "./PromptDialog";

export interface Place {
  id: string;
  path: string;
  folder: boolean;
}

/** Lists, adds, changes and deletes tasks. Each change is saved at once. */
export function TasksDialog({ tasks, places, onSave, onClose }: {
  tasks: Task[];
  /** Where a task can be offered. */
  places: Place[];
  onSave: (tasks: Task[]) => Promise<void>;
  onClose: () => void;
}) {
  const [draft, setDraft] = useState<Task | null>(null);
  const [error, setError] = useState<string | null>(null);
  const set = (change: Partial<Task>) => setDraft((d) => d && { ...d, ...change });
  const save = async (next: Task[]) => {
    try {
      await onSave(next);
      setError(null);
      setDraft(null);
    } catch (e) {
      setError(String(e));
    }
  };
  const warning = error && (
    <p className="warning" role="alert">
      {error}
    </p>
  );

  if (!draft) {
    const sorted = [...tasks].sort((a, b) => a.name.localeCompare(b.name, undefined, { numeric: true }));
    return (
      <Dialog key="list" title="Tasks" onCancel={onClose} onSubmit={onClose}>
        <p className="muted">Saved commands to run in SSH, Telnet and serial sessions.</p>
        {sorted.length > 0 && (
          <ul className="tasks">
            {sorted.map((task) => (
              <li key={task.id}>
                <div className="grow">
                  <div className="name">{task.name}</div>
                  <div className="muted">{task.scope ? (places.find((p) => p.id === task.scope)?.path ?? "A connection that is gone") : "Every connection"}</div>
                </div>
                <button type="button" aria-label={`Edit ${task.name}`} onClick={() => setDraft(task)}>
                  Edit
                </button>
                <button type="button" aria-label={`Delete ${task.name}`} onClick={() => save(tasks.filter((t) => t.id !== task.id))}>
                  Delete
                </button>
              </li>
            ))}
          </ul>
        )}
        {warning}
        <footer>
          <button type="button" onClick={() => setDraft({ id: crypto.randomUUID(), name: "", command: "", scope: null, confirm: false })}>
            New task
          </button>
          <button className="primary">Done</button>
        </footer>
      </Dialog>
    );
  }

  const known = tasks.some((t) => t.id === draft.id);
  const choices = (folder: boolean) =>
    places
      .filter((p) => p.folder === folder)
      .map((p) => (
        <option key={p.id} value={p.id}>
          {p.path}
        </option>
      ));
  return (
    <Dialog
      key="edit"
      title={known ? "Edit task" : "New task"}
      onCancel={() => setDraft(null)}
      onSubmit={() => {
        const task = { ...draft, name: draft.name.trim() };
        save(known ? tasks.map((t) => (t.id === task.id ? task : t)) : [...tasks, task]);
      }}
    >
      <label>
        Name
        <input required autoFocus pattern=".*\S.*" title="A name" value={draft.name} onChange={(e) => set({ name: e.target.value })} />
      </label>
      <label>
        Commands
        <textarea required className="code" rows={5} spellCheck={false} value={draft.command} onChange={(e) => set({ command: e.target.value })} />
      </label>
      <p className="muted">Saved as plain text, so leave passwords out.</p>
      <label>
        Offer it on
        <select value={draft.scope ?? ""} onChange={(e) => set({ scope: e.target.value || null })}>
          <option value="">Every SSH, Telnet and serial connection</option>
          <optgroup label="Everything in a folder">{choices(true)}</optgroup>
          <optgroup label="One connection">{choices(false)}</optgroup>
        </select>
      </label>
      <label className="check">
        <input type="checkbox" checked={draft.confirm} onChange={(e) => set({ confirm: e.target.checked })} />
        Ask before running it
      </label>
      {warning}
      <footer>
        <button type="button" onClick={() => setDraft(null)}>
          Cancel
        </button>
        <button className="primary">Save</button>
      </footer>
    </Dialog>
  );
}
