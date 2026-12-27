import { useState } from "react";
import * as api from "./api";
import { Dialog } from "./PromptDialog";

export interface ReadFile {
  name: string;
  nodes: api.Node[];
  notes: string[];
  error: string | null;
}

/** Reads the chosen files. One that can't be read doesn't stop the others. */
export const readFiles = (files: File[]): Promise<ReadFile[]> =>
  Promise.all(
    files.map(async (file) => {
      try {
        const { nodes, notes } = await api.readImport(await file.arrayBuffer());
        // An .rdp file and an unnamed document are called after their file.
        const stem = file.name.replace(/\.[^.]+$/, "");
        const named = nodes.map((n) => (n.name ? n : { ...n, name: n.parentId === null ? stem : "Unnamed" }));
        return { name: file.name, nodes: named, notes, error: null };
      } catch (e) {
        return { name: file.name, nodes: [], notes: [], error: String(e) };
      }
    }),
  );

const plural = (n: number, word: string) => `${n} ${word}${n === 1 ? "" : "s"}`;

export function ImportDialog({ files, folders, onCancel, onImport }: {
  files: ReadFile[];
  /** Where the connections can go. */
  folders: { id: string; path: string }[];
  onCancel: () => void;
  onImport: (nodes: api.Node[]) => Promise<void>;
}) {
  const [into, setInto] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const nodes = files.flatMap((f) => f.nodes);
  const connections = nodes.filter((n) => n.kind !== "folder");
  const inFolders = nodes.length - connections.length;

  if (!nodes.length) {
    return (
      <Dialog title="Nothing to import" onCancel={onCancel} onSubmit={onCancel}>
        {files.map((f, i) => (
          <p key={i}>
            <strong>{f.name}</strong>: {f.error}
          </p>
        ))}
        <footer>
          <button className="primary">OK</button>
        </footer>
      </Dialog>
    );
  }

  const submit = async () => {
    setBusy(true);
    try {
      await onImport(nodes.map((n) => (n.parentId === null ? { ...n, parentId: into || null } : n)));
    } catch (e) {
      setError(String(e));
      setBusy(false);
    }
  };

  return (
    <Dialog title={`Import ${plural(connections.length, "connection")}${inFolders ? ` in ${plural(inFolders, "folder")}` : ""}`} onCancel={onCancel} onSubmit={submit}>
      <ul className="found" tabIndex={0} aria-label="Connections found">
        {connections.map((n) => (
          <li key={n.id}>
            <span className="kind">{n.kind === "telnet" ? "TEL" : n.kind.toUpperCase()}</span>
            <span className="name">{n.name}</span>
            <span className="muted">
              {n.host}
              {n.port !== null && ` port ${n.port}`}
            </span>
          </li>
        ))}
      </ul>
      {files.map((f, i) =>
        f.error || f.notes.length ? (
          <div key={i} className="findings">
            <strong>{f.name}</strong>
            {f.error ? (
              <p className="warning">{f.error}</p>
            ) : (
              <ul>
                {f.notes.map((note) => (
                  <li key={note}>{note}</li>
                ))}
              </ul>
            )}
          </div>
        ) : null,
      )}
      {folders.length > 0 && (
        <label>
          Import into
          <select value={into} onChange={(e) => setInto(e.target.value)}>
            <option value="">Top level</option>
            {folders.map((f) => (
              <option key={f.id} value={f.id}>
                {f.path}
              </option>
            ))}
          </select>
        </label>
      )}
      {error && (
        <p className="warning" role="alert">
          {error}
        </p>
      )}
      <footer>
        <button type="button" onClick={onCancel}>
          Cancel
        </button>
        <button className="primary" autoFocus disabled={busy}>
          Import
        </button>
      </footer>
    </Dialog>
  );
}
