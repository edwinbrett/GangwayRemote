import { useEffect, useState } from "react";
import * as api from "./api";
import { Dialog } from "./PromptDialog";

/** Folders on this computer that the server of one connection may use. */
export function FoldersDialog({ node, onClose }: { node: api.Node; onClose: () => void }) {
  const [folders, setFolders] = useState<api.LocalFolder[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const failed = (e: unknown) => setError(String(e));
  useEffect(() => {
    api.foldersGet(node.id).then(setFolders, failed);
  }, [node.id]);
  const set = (index: number, change: Partial<api.LocalFolder>) => setFolders((all) => all!.map((f, i) => (i === index ? { ...f, ...change } : f)));
  const save = () => {
    const chosen = folders!.map((f) => ({ ...f, path: f.path.trim() })).filter((f) => f.path);
    api.foldersSet(node.id, chosen).then(onClose, failed);
  };
  return (
    <Dialog title={`Folders for "${node.name}"`} onCancel={onClose} onSubmit={save}>
      <p>The server can use these folders on this computer, and everything in them, as drives. Only share them with a server you trust.</p>
      {folders?.map((folder, index) => (
        <div key={index}>
          <div className="row path">
            <label className="grow">
              Folder
              <input spellCheck={false} autoFocus={!folder.path} placeholder={"C:\\Transfer"} value={folder.path} onChange={(e) => set(index, { path: e.target.value })} />
            </label>
            <button
              type="button"
              onClick={async () => {
                const path = await api.pickFolder();
                if (path) set(index, { path });
              }}
            >
              Browse…
            </button>
            <button type="button" onClick={() => setFolders(folders.filter((_, i) => i !== index))}>
              Remove
            </button>
          </div>
          <label className="check">
            <input type="checkbox" checked={!folder.readOnly} onChange={(e) => set(index, { readOnly: !e.target.checked })} />
            The server can also change and delete files
          </label>
        </div>
      ))}
      {folders && (
        <button type="button" onClick={() => setFolders([...folders, { path: "", readOnly: false }])}>
          Add a folder
        </button>
      )}
      <p className="muted">Your choice is only saved on this computer, and counts from the next time you connect.</p>
      {error && (
        <p className="warning" role="alert">
          {error}
        </p>
      )}
      <footer>
        <button type="button" onClick={onClose}>
          Cancel
        </button>
        <button className="primary" disabled={!folders}>
          Save
        </button>
      </footer>
    </Dialog>
  );
}
