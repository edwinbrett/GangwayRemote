import { getCurrentWebview } from "@tauri-apps/api/webview";
import { useEffect, useMemo, useRef, useState } from "react";
import * as api from "./api";
import { Menu } from "./Menu";
import { Dialog } from "./PromptDialog";

type SortKey = "name" | "size" | "modified";

type Question =
  | { kind: "name"; old: string | null; text: string; error: string | null }
  | { kind: "delete"; names: string[] }
  | { kind: "replace"; paths: string[]; names: string[] };

const join = (folder: string, name: string) => `${folder.replace(/\/+$/, "")}/${name}`;
const parent = (path: string) => path.replace(/\/+$/, "").replace(/\/[^/]*$/, "") || "/";
const localName = (path: string) => path.split(/[\\/]/).filter(Boolean).pop() ?? path;

export function formatSize(bytes: number) {
  if (bytes < 1000) return `${bytes} B`;
  const units = ["KB", "MB", "GB", "TB", "PB"];
  let unit = -1;
  // As rounded, so that nothing shows as 1000 KB.
  for (; unit < 0 || (bytes >= 999.5 && unit < units.length - 1); unit++) bytes /= 1000;
  return `${bytes.toFixed(bytes < 9.95 ? 1 : 0)} ${units[unit]}`;
}
const formatDate = (seconds: number | null) =>
  seconds === null ? "" : new Date(seconds * 1000).toLocaleString(undefined, { dateStyle: "short", timeStyle: "short" });

const list = (names: string[]) => (names.length === 1 ? `"${names[0]}"` : `${names.length} items`);

/** The files of an SSH session's server, and what is being copied. */
export function FilePanel({ session, connected, visible, path, onPath, transfers, onDismiss }: {
  session: string;
  connected: boolean;
  visible: boolean;
  /** Where it was last. Empty for the home folder. */
  path: string;
  onPath: (path: string) => void;
  transfers: api.Transfer[];
  onDismiss: (ids: string[]) => void;
}) {
  const [listing, setListing] = useState<api.Listing | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [typed, setTyped] = useState(path);
  const [sort, setSort] = useState<{ key: SortKey; down: boolean }>({ key: "name", down: false });
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [current, setCurrent] = useState<string | null>(null);
  const [question, setQuestion] = useState<Question | null>(null);
  const [menu, setMenu] = useState<{ x: number; y: number } | null>(null);
  const [dropping, setDropping] = useState(false);
  const panel = useRef<HTMLElement>(null);
  const rows = useRef<HTMLDivElement>(null);
  const anchor = useRef<string | null>(null);
  const request = useRef(0);

  const entries = useMemo(() => {
    const byName = (a: api.FileEntry, b: api.FileEntry) => a.name.localeCompare(b.name, undefined, { numeric: true });
    const order = (a: api.FileEntry, b: api.FileEntry) => {
      const by = sort.key === "name" ? byName(a, b) : (a[sort.key] ?? 0) - (b[sort.key] ?? 0) || byName(a, b);
      return Number(b.folder) - Number(a.folder) || (sort.down ? -by : by);
    };
    return [...(listing?.entries ?? [])].sort(order);
  }, [listing, sort]);

  const pick = (names: string[], at: string | null = names[0] ?? null) => {
    setSelected(new Set(names));
    setCurrent(at);
    anchor.current = at;
  };

  /** Stays where it is if the folder can't be read. */
  const load = async (to: string, choose?: string) => {
    const id = ++request.current;
    setBusy(true);
    try {
      const next = await api.listFiles(session, to);
      if (id !== request.current) return;
      const names = new Set(next.entries.map((e) => e.name));
      if (choose !== undefined || next.path !== listing?.path) pick(choose !== undefined && names.has(choose) ? [choose] : []);
      else setSelected((old) => new Set([...old].filter((n) => names.has(n))));
      setListing(next);
      // Refreshing leaves alone what is being typed.
      if (to !== listing?.path) setTyped(next.path);
      setError(null);
      onPath(next.path);
    } catch (e) {
      if (id === request.current) setError(String(e));
    } finally {
      if (id === request.current) setBusy(false);
    }
  };
  const refresh = (choose?: string) => load(listing?.path ?? path, choose);

  // Also after the connection was made again.
  useEffect(() => {
    if (connected) refresh();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [connected]);

  const uploaded = transfers.filter((t) => t.upload && t.remote === listing?.path && !api.underWay(t)).length;
  useEffect(() => {
    if (connected && uploaded) refresh();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [uploaded]);

  useEffect(() => {
    if (current !== null) rows.current?.querySelector('[data-current="true"]')?.scrollIntoView({ block: "nearest" });
  }, [current]);

  /** Shows what went wrong, and says whether it worked. */
  const attempt = async (work: () => Promise<unknown>) => {
    try {
      await work();
      setError(null);
      return true;
    } catch (e) {
      setError(String(e));
      return false;
    }
  };

  const here = listing?.path ?? "/";
  const chosen = entries.filter((e) => selected.has(e.name));
  const open = (entry: api.FileEntry) => (entry.folder ? load(join(here, entry.name)) : download([entry]));
  const up = () => load(parent(here), localName(here));
  const download = (from: api.FileEntry[], folder: string | null = null) =>
    attempt(() => api.downloadFiles(session, from.map((e) => join(here, e.name)), folder));
  const downloadTo = () =>
    attempt(async () => {
      const folder = await api.pickFolder();
      if (folder) await api.downloadFiles(session, chosen.map((e) => join(here, e.name)), folder);
    });
  const upload = (paths: string[]) =>
    attempt(async () => {
      if (!paths.length) return;
      // What is on screen may be out of date.
      const now = await api.listFiles(session, here);
      const taken = new Set(now.entries.map((e) => e.name));
      const names = paths.map(localName).filter((n) => taken.has(n));
      if (names.length) setQuestion({ kind: "replace", paths, names });
      else await api.uploadFiles(session, paths, here);
    });
  const askName = (old: string | null) => setQuestion({ kind: "name", old, text: old ?? "", error: null });

  // The system reports drops to the window, as pages aren't told where files are.
  const onDrop = useRef(upload);
  onDrop.current = upload;
  const accepts = useRef(false);
  accepts.current = visible && connected && !!listing && !question;
  useEffect(() => {
    const unlisten = getCurrentWebview().onDragDropEvent(({ payload }) => {
      if (payload.type === "leave") return setDropping(false);
      const box = panel.current!.getBoundingClientRect();
      const [x, y] = [payload.position.x / window.devicePixelRatio, payload.position.y / window.devicePixelRatio];
      const inside = accepts.current && !document.querySelector("dialog") && x >= box.left && x < box.right && y >= box.top && y < box.bottom;
      setDropping(inside && payload.type !== "drop");
      if (inside && payload.type === "drop") onDrop.current(payload.paths);
    });
    return () => void unlisten.then((stop) => stop());
  }, []);

  const click = (event: React.MouseEvent, name: string) => {
    if (event.shiftKey) {
      const names = entries.map((e) => e.name);
      const [a, b] = [Math.max(0, names.indexOf(anchor.current ?? name)), names.indexOf(name)];
      setSelected(new Set(names.slice(Math.min(a, b), Math.max(a, b) + 1)));
      setCurrent(name);
    } else if (event.ctrlKey || event.metaKey) {
      const next = new Set(selected);
      if (!next.delete(name)) next.add(name);
      setSelected(next);
      setCurrent(name);
      anchor.current = name;
    } else pick([name]);
  };

  const key = (event: React.KeyboardEvent) => {
    const index = entries.findIndex((e) => e.name === current);
    const go = (to: number) => {
      const entry = entries[Math.max(0, Math.min(entries.length - 1, to))];
      if (!entry) return;
      if (event.shiftKey) click({ shiftKey: true } as React.MouseEvent, entry.name);
      else pick([entry.name]);
    };
    const actions: Record<string, () => unknown> = {
      ArrowDown: () => go(index + 1),
      ArrowUp: () => go(index - 1),
      Home: () => go(0),
      End: () => go(entries.length - 1),
      Enter: () => chosen.length === 1 && open(chosen[0]),
      Backspace: up,
      F2: () => chosen.length === 1 && askName(chosen[0].name),
      F5: () => refresh(),
      Delete: () => chosen.length && setQuestion({ kind: "delete", names: chosen.map((e) => e.name) }),
    };
    const all = (event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "a";
    if (!all && !actions[event.key]) return;
    event.preventDefault();
    if (all) setSelected(new Set(entries.map((e) => e.name)));
    else actions[event.key]();
  };

  const context = (event: React.MouseEvent) => {
    event.preventDefault();
    const mouse = event.button === 2;
    const row = mouse ? (event.target as Element).closest<HTMLElement>("[data-name]") : rows.current!.querySelector<HTMLElement>('[data-current="true"]');
    const name = row?.dataset.name;
    if (name === undefined) pick([]);
    else if (!selected.has(name)) pick([name]);
    const box = (row ?? rows.current!).getBoundingClientRect();
    setMenu({ x: mouse ? event.clientX : box.x + 24, y: mouse ? event.clientY : box.y + 24 });
  };

  const submit = async () => {
    if (!question) return;
    if (question.kind === "name") {
      const name = question.text.trim();
      const problem = !name ? "Enter a name." : /\//.test(name) || name === "." || name === ".." ? "That name can't be used." : null;
      if (problem) return setQuestion({ ...question, error: problem });
      if (name !== question.old) {
        try {
          if (question.old === null) await api.makeFolder(session, join(here, name));
          else await api.renameFile(session, join(here, question.old), join(here, name));
        } catch (e) {
          return setQuestion({ ...question, error: String(e) });
        }
        refresh(name);
      }
      return setQuestion(null);
    }
    setQuestion(null);
    if (question.kind === "replace") return attempt(() => api.uploadFiles(session, question.paths, here));
    setBusy(true);
    const worked = await attempt(() => api.deleteFiles(session, question.names.map((n) => join(here, n))));
    // Some of it may be gone even so. Listing again would clear the message.
    if (worked) return refresh();
    setBusy(false);
    api.listFiles(session, here).then(setListing, () => {});
  };

  const header = (key: SortKey, label: string) => (
    <button
      className={key}
      aria-label={`Sort by ${label.toLowerCase()}`}
      onClick={() => setSort({ key, down: sort.key === key ? !sort.down : key !== "name" })}
    >
      {label}
      {sort.key === key && <span aria-hidden="true"> {sort.down ? "\u2193" : "\u2191"}</span>}
    </button>
  );
  const finished = transfers.filter((t) => !api.underWay(t));

  return (
    <section ref={panel} className="files" aria-label="Files" data-dropping={dropping}>
      <div className="bar">
        <button className="icon" aria-label="Up one folder" title="Up one folder" disabled={!connected || !listing || here === "/"} onClick={up}>
          <Icon d="M10 16V4M4.5 9.5 10 4l5.5 5.5" />
        </button>
        <input
          aria-label="Folder"
          spellCheck={false}
          autoComplete="off"
          value={typed}
          disabled={!connected}
          onChange={(e) => setTyped(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") load(typed.trim());
            if (e.key === "Escape") setTyped(here);
          }}
        />
        <button className="icon" aria-label="Refresh" title="Refresh" disabled={!connected} onClick={() => refresh()}>
          <Icon d="M16 10a6 6 0 1 1-1.8-4.3M16 3v4h-4" />
        </button>
        <button className="icon" aria-label="New folder" title="New folder" disabled={!connected || !listing} onClick={() => askName(null)}>
          <Icon d="M2.5 15.5v-11h5l2 2h8v9zM10 8.7v4.6M7.7 11h4.6" />
        </button>
        <button className="icon" aria-label="Upload files" title="Upload files" disabled={!connected || !listing} onClick={() => attempt(async () => upload(await api.pickFiles()))}>
          <Icon d="M10 13V3.5M6 7.5l4-4 4 4M3 13v3.5h14V13" />
        </button>
      </div>
      {error && (
        <p className="warning" role="alert">
          {error}
        </p>
      )}
      <div className="head">
        {header("name", "Name")}
        {header("size", "Size")}
        {header("modified", "Modified")}
      </div>
      <div
        ref={rows}
        className="rows"
        role="listbox"
        aria-label={`Files in ${here}`}
        aria-multiselectable="true"
        aria-busy={busy}
        aria-activedescendant={current !== null && entries.some((e) => e.name === current) ? `${session}-${entries.findIndex((e) => e.name === current)}` : undefined}
        tabIndex={0}
        inert={!connected}
        onKeyDown={key}
        onContextMenu={context}
        onClick={(e) => e.target === e.currentTarget && pick([])}
      >
        {entries.map((entry, i) => (
          <div
            key={entry.name}
            id={`${session}-${i}`}
            className="file"
            role="option"
            aria-selected={selected.has(entry.name)}
            data-current={entry.name === current}
            data-name={entry.name}
            title={entry.name}
            onClick={(e) => click(e, entry.name)}
            onDoubleClick={() => open(entry)}
          >
            <Icon d={entry.folder ? "M2.5 15.5v-11h5l2 2h8v9z" : "M5 2.5h6.5L15 6v11.5H5zM11.5 2.5V6H15"} />
            <span className="name">
              {entry.name}
              {entry.link && <span className="muted"> (link)</span>}
            </span>
            <span className="size">{entry.folder ? "" : formatSize(entry.size)}</span>
            <span className="modified">{formatDate(entry.modified)}</span>
          </div>
        ))}
        {listing && entries.length === 0 && <p className="muted">This folder is empty. Drop files here to upload them.</p>}
        {!listing && !error && <p className="muted">{connected ? "Opening\u2026" : "Not connected."}</p>}
      </div>
      {transfers.length > 0 && (
        <div className="transfers">
          <div className="bar">
            <h3>Transfers</h3>
            {finished.length > 0 && <button onClick={() => onDismiss(finished.map((t) => t.id))}>Clear finished</button>}
          </div>
          <ul>
            {transfers.map((t) => (
              <li key={t.id} data-state={t.state}>
                <Icon d={t.upload ? "M10 16V4M4.5 9.5 10 4l5.5 5.5" : "M10 4v12M4.5 10.5 10 16l5.5-5.5"} label={t.upload ? "Upload" : "Download"} />
                <div className="grow">
                  <div className="name" title={t.name}>
                    {t.name}
                  </div>
                  {t.state === "running" && <progress aria-label={t.name} value={t.total ? t.done : undefined} max={t.total || 1} />}
                  <div className={t.state === "failed" ? "warning" : "muted"}>{describe(t)}</div>
                </div>
                {api.underWay(t) ? (
                  <button onClick={() => api.cancelTransfer(session, t.id)}>Cancel</button>
                ) : (
                  t.state === "done" && !t.upload && <button onClick={() => attempt(() => api.showLocal(t.local))}>Show</button>
                )}
              </li>
            ))}
          </ul>
        </div>
      )}
      {menu && (
        <Menu
          x={menu.x}
          y={menu.y}
          onClose={() => {
            setMenu(null);
            rows.current?.focus();
          }}
        >
          {chosen.length > 0 ? (
            <>
              {chosen.length === 1 && chosen[0].folder && (
                <button role="menuitem" onClick={() => open(chosen[0])}>
                  Open
                </button>
              )}
              <button role="menuitem" onClick={() => download(chosen)}>
                Download
              </button>
              <button role="menuitem" onClick={downloadTo}>
                Download to…
              </button>
              <button role="menuitem" onClick={() => navigator.clipboard.writeText(chosen.map((e) => join(here, e.name)).join("\n"))}>
                Copy path
              </button>
              {chosen.length === 1 && (
                <button role="menuitem" onClick={() => askName(chosen[0].name)}>
                  Rename
                </button>
              )}
              <button role="menuitem" onClick={() => setQuestion({ kind: "delete", names: chosen.map((e) => e.name) })}>
                Delete
              </button>
            </>
          ) : (
            <>
              <button role="menuitem" onClick={() => attempt(async () => upload(await api.pickFiles()))}>
                Upload files
              </button>
              <button role="menuitem" onClick={() => askName(null)}>
                New folder
              </button>
              <button role="menuitem" onClick={() => refresh()}>
                Refresh
              </button>
            </>
          )}
        </Menu>
      )}
      {question?.kind === "name" && (
        <Dialog title={question.old === null ? "New folder" : `Rename "${question.old}"`} onCancel={() => setQuestion(null)} onSubmit={submit}>
          <label>
            Name
            <input autoFocus autoComplete="off" spellCheck={false} value={question.text} onChange={(e) => setQuestion({ ...question, text: e.target.value, error: null })} />
          </label>
          {question.error && (
            <p className="warning" role="alert">
              {question.error}
            </p>
          )}
          <footer>
            <button type="button" onClick={() => setQuestion(null)}>
              Cancel
            </button>
            <button className="primary">{question.old === null ? "Create" : "Rename"}</button>
          </footer>
        </Dialog>
      )}
      {question?.kind === "delete" && (
        <Dialog title={`Delete ${list(question.names)} from the server?`} onCancel={() => setQuestion(null)} onSubmit={submit}>
          <p>Folders are deleted with everything in them. This can't be undone.</p>
          <footer>
            <button type="button" autoFocus onClick={() => setQuestion(null)}>
              Cancel
            </button>
            <button className="danger">Delete</button>
          </footer>
        </Dialog>
      )}
      {question?.kind === "replace" && (
        <Dialog title={`Replace ${list(question.names)} on the server?`} onCancel={() => setQuestion(null)} onSubmit={submit}>
          <p>Files with the same names are overwritten. Folders keep whatever else is in them.</p>
          <footer>
            <button type="button" autoFocus onClick={() => setQuestion(null)}>
              Cancel
            </button>
            <button className="danger">Replace</button>
          </footer>
        </Dialog>
      )}
    </section>
  );
}

function describe(t: api.Transfer) {
  switch (t.state) {
    case "queued":
      return "Waiting";
    case "running":
      return t.total ? `${formatSize(t.done)} of ${formatSize(t.total)}` : formatSize(t.done);
    case "done":
      return `Done, ${formatSize(t.done)}`;
    case "cancelled":
      return "Cancelled";
    case "failed":
      return t.error;
  }
}

function Icon({ d, label }: { d: string; label?: string }) {
  return (
    <svg viewBox="0 0 20 20" width="16" height="16" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinejoin="round" strokeLinecap="round" role={label ? "img" : undefined} aria-label={label} aria-hidden={label ? undefined : true}>
      <path d={d} />
    </svg>
  );
}
