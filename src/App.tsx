import { useEffect, useMemo, useRef, useState } from "react";
import * as api from "./api";
import logoOnDark from "./assets/logo-on-dark.svg";
import logoOnLight from "./assets/logo-on-light.svg";
import { Editor } from "./Editor";
import { ImportDialog, readFiles, type ReadFile } from "./ImportDialog";
import { jumpOf } from "./jump";
import { Menu } from "./Menu";
import { Dialog } from "./PromptDialog";
import { looksLikeAddress, parseAddress, shortAddress, type QuickKind } from "./quick";
import { hasTerminal, tasksFor } from "./tasks";
import { TasksDialog } from "./TasksDialog";
import { Workspace, type WorkspaceHandle } from "./Workspace";

const byName = (a: api.Node, b: api.Node) =>
  Number(b.kind === "folder") - Number(a.kind === "folder") || a.name.localeCompare(b.name, undefined, { numeric: true });

export function App() {
  const [document, setDocument] = useState<api.Document | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [selected, setSelected] = useState<string | null>(null);
  const [collapsed, setCollapsed] = useState<Set<string>>(new Set());
  const [filter, setFilter] = useState("");
  const [editing, setEditing] = useState<{ node: api.Node; isNew: boolean } | null>(null);
  const [deleting, setDeleting] = useState<api.Node | null>(null);
  const [importing, setImporting] = useState<ReadFile[] | null>(null);
  /** For a row of the list, or for the button that opened it. */
  const [menu, setMenu] = useState<{ node: api.Node | null; button?: "plus" | "gear"; x: number; y: number } | null>(null);
  const [taskMenu, setTaskMenu] = useState<{ node: api.Node; x: number; y: number } | null>(null);
  const [managing, setManaging] = useState(false);
  const [vaultOpen, setVaultOpen] = useState(false);
  const plus = useRef<HTMLButtonElement>(null);
  const gear = useRef<HTMLButtonElement>(null);
  const picker = useRef<HTMLInputElement>(null);
  const workspace = useRef<WorkspaceHandle>(null);
  const search = useRef<HTMLInputElement>(null);

  useEffect(() => {
    api.loadDocument().then(setDocument, (e) => setError(String(e)));
  }, []);

  const nodes = document?.nodes ?? [];
  const tasks = document?.tasks ?? [];
  const selectedNode = nodes.find((n) => n.id === selected);

  const rows = useMemo(() => {
    const query = filter.trim().toLowerCase();
    if (query) {
      return nodes
        .filter((n) => n.kind !== "folder" && `${n.name} ${n.host}`.toLowerCase().includes(query))
        .sort(byName)
        .map((node) => ({ node, depth: 0 }));
    }
    const out: { node: api.Node; depth: number }[] = [];
    const walk = (parent: string | null, depth: number) => {
      for (const node of nodes.filter((n) => n.parentId === parent).sort(byName)) {
        out.push({ node, depth });
        if (node.kind === "folder" && !collapsed.has(node.id)) walk(node.id, depth + 1);
      }
    };
    walk(null, 0);
    return out;
  }, [nodes, filter, collapsed]);

  const address = filter && (rows.length === 0 || looksLikeAddress(filter)) ? parseAddress(filter, (localStorage.getItem("quickKind") as QuickKind) ?? undefined) : null;

  /** Opens an address without saving it. */
  const quickConnect = (kind: QuickKind) => {
    const { host, port, username } = address!;
    const node = api.newNode(kind, null);
    // Only an address says that it is one of these, so they are no guess for the next one.
    if (kind !== "serial" && kind !== "web") localStorage.setItem("quickKind", kind);
    setFilter("");
    workspace.current!.open({ ...node, name: username ? `${username}@${host}` : kind === "web" ? shortAddress(host) : host, host, port, credential: { ...node.credential, mode: "prompt", username }, quick: true });
  };

  const commit = async (next: api.Node[], nextTasks = tasks) => {
    const updated = { version: document!.version, nodes: next, tasks: nextTasks };
    await api.saveDocument(updated);
    setDocument(updated);
  };

  const toggle = (id: string) =>
    setCollapsed((old) => {
      const next = new Set(old);
      if (!next.delete(id)) next.add(id);
      return next;
    });

  const open = (node: api.Node) => {
    if (node.kind === "folder") return toggle(node.id);
    workspace.current!.open(node);
  };

  const create = (kind: api.Kind) => {
    const parent = selectedNode?.kind === "folder" ? selectedNode.id : (selectedNode?.parentId ?? null);
    setEditing({ node: api.newNode(kind, parent), isNew: true });
  };

  const descendants = (id: string): string[] =>
    nodes.filter((n) => n.parentId === id).flatMap((n) => [n.id, ...descendants(n.id)]);

  const lostTasks = deleting ? tasks.filter((t) => t.scope && [deleting.id, ...descendants(deleting.id)].includes(t.scope)) : [];

  const gone = new Set(deleting ? [deleting.id, ...descendants(deleting.id)] : []);
  /** Kept, but reached through something that is about to go. */
  const cutOff = nodes.filter((n) => !gone.has(n.id) && n.jump && gone.has(n.jump));

  const folderPath = (node: api.Node): string => {
    const parent = nodes.find((n) => n.id === node.parentId);
    return parent ? `${folderPath(parent)} / ${node.name}` : node.name;
  };

  const nodeMenu = (event: React.MouseEvent) => {
    event.preventDefault();
    // The menu key acts on the selected row, not on what's under the pointer.
    const mouse = event.button === 2;
    const row = mouse ? (event.target as Element).closest('[role="treeitem"]') : window.document.getElementById(`node-${selected}`);
    const node = rows.find((r) => `node-${r.node.id}` === row?.id)?.node;
    if (!node) return;
    const box = row!.getBoundingClientRect();
    setSelected(node.id);
    setMenu({ node, x: mouse ? event.clientX : box.x + 24, y: mouse ? event.clientY : box.bottom });
  };

  const buttonMenu = (button: "plus" | "gear") => {
    const box = { plus, gear }[button].current!.getBoundingClientRect();
    if (button === "gear") {
      setVaultOpen(false);
      api.bitwardenUnlocked().then(setVaultOpen, () => {});
    }
    setMenu(menu?.button === button ? null : { node: null, button, x: box.x, y: box.bottom + 4 });
  };

  const treeKey = (event: React.KeyboardEvent) => {
    const index = rows.findIndex((r) => r.node.id === selected);
    const node = rows[index]?.node;
    const go = (to: number) => rows[to] && setSelected(rows[to].node.id);
    const actions: Record<string, () => void> = {
      ArrowDown: () => go(index + 1),
      ArrowUp: () => go(index - 1),
      Home: () => go(0),
      End: () => go(rows.length - 1),
      ArrowRight: () => node && collapsed.has(node.id) && toggle(node.id),
      ArrowLeft: () => {
        if (node?.kind === "folder" && !collapsed.has(node.id)) toggle(node.id);
        else if (node?.parentId) setSelected(node.parentId);
      },
      Enter: () => node && open(node),
      F2: () => node && setEditing({ node, isNew: false }),
      Delete: () => node && setDeleting(node),
    };
    if (actions[event.key]) {
      event.preventDefault();
      actions[event.key]();
    }
  };

  if (error || !document) {
    return (
      <main className="empty" role={error ? "alert" : undefined}>
        {error && (
          <>
            <h1>Your connections couldn't be opened</h1>
            <p>{error}</p>
            <p>Nothing was changed. The previous version is in the same folder with .bak on the end of its name.</p>
          </>
        )}
      </main>
    );
  }

  return (
    <div className="app">
      <aside>
        <div className="toolbar">
          <input
            ref={search}
            type="search"
            aria-label="Search connections, or type an address to connect to"
            placeholder="Search or connect to…"
            value={filter}
            onChange={(e) => setFilter(e.target.value)}
            onKeyDown={(e) => {
              if (e.key !== "Enter" || !filter) return;
              if (rows[0]) open(rows[0].node);
              else if (address) quickConnect(address.kinds[0]);
            }}
          />
          <button ref={plus} className="icon" aria-label="Add" title="Add a connection or folder" aria-haspopup="menu" aria-expanded={menu?.button === "plus"} onClick={() => buttonMenu("plus")}>
            <svg viewBox="0 0 20 20" width="16" height="16" fill="none" stroke="currentColor" strokeWidth="2.4" strokeLinecap="round" aria-hidden="true">
              <path d="M10 3.5v13M3.5 10h13" />
            </svg>
          </button>
          <button ref={gear} className="icon" aria-label="Import and tasks" title="Import and tasks" aria-haspopup="menu" aria-expanded={menu?.button === "gear"} onClick={() => buttonMenu("gear")}>
            <svg viewBox="0 0 20 20" width="16" height="16" fill="none" stroke="currentColor" aria-hidden="true">
              <circle cx="10" cy="10" r="7.6" strokeWidth="2.6" strokeDasharray="2.985 2.985" />
              <circle cx="10" cy="10" r="4.9" strokeWidth="3" />
            </svg>
          </button>
          <input
            ref={picker}
            type="file"
            hidden
            multiple
            accept=".rdp,.rtsz,.rtsx,.rdm,.xml,.json"
            onChange={async (e) => {
              const files = [...e.target.files!];
              // So that choosing the same file again counts as a change.
              e.target.value = "";
              if (files.length) setImporting(await readFiles(files));
            }}
          />
        </div>
        {address && (
          <div className="quick" role="group" aria-label="Quick connect">
            <p className="muted">Connect without saving</p>
            {address.kinds.map((kind) => (
              <button key={kind} onClick={() => quickConnect(kind)}>
                <span className="kind">{api.badge(kind)}</span>
                <span className="name">
                  {address.username && `${address.username}@`}
                  {address.host}
                  {address.port !== null && ` port ${address.port}`}
                </span>
              </button>
            ))}
          </div>
        )}
        <div className="tree" role="tree" aria-label="Connections" tabIndex={0} onKeyDown={treeKey} onContextMenu={nodeMenu} aria-activedescendant={selected ? `node-${selected}` : undefined}>
          {rows.map(({ node, depth }) => (
            <div
              key={node.id}
              id={`node-${node.id}`}
              role="treeitem"
              aria-level={depth + 1}
              aria-selected={node.id === selected}
              aria-expanded={node.kind === "folder" ? !collapsed.has(node.id) : undefined}
              className={`node ${node.kind}`}
              style={{ paddingLeft: 10 + depth * 16 }}
              title={(node.host || node.name) + (node.kind !== "folder" && jumpOf(nodes, node) ? ` through ${jumpOf(nodes, node)!.name}` : "")}
              onClick={() => {
                setSelected(node.id);
                if (node.kind === "folder") toggle(node.id);
              }}
              onDoubleClick={() => node.kind !== "folder" && open(node)}
            >
              <span className="kind">{node.kind === "folder" ? (collapsed.has(node.id) ? "▸" : "▾") : api.badge(node.kind)}</span>
              <span className="name">{node.name}</span>
            </div>
          ))}
          {rows.length === 0 && !address && <p className="muted">{filter ? "No connections match." : "No connections yet."}</p>}
        </div>
        {selectedNode && (
          <div className="actions">
            {selectedNode.kind !== "folder" && (
              <button className="primary" onClick={() => open(selectedNode)}>
                Connect
              </button>
            )}
            <button onClick={() => setEditing({ node: selectedNode, isNew: false })}>Edit</button>
            <button onClick={() => setDeleting(selectedNode)}>Delete</button>
          </div>
        )}
      </aside>
      <main>
        <Workspace
          ref={workspace}
          canSave={(node) => !!node.quick && !nodes.some((n) => n.id === node.id)}
          onTasks={() => setManaging(true)}
          onSave={({ quick, ...node }) => setEditing({ node, isNew: true })}
        >
          <picture>
            <source srcSet={logoOnDark} media="(prefers-color-scheme: dark)" />
            <img className="logo" src={logoOnLight} alt="Gangway Remote" />
          </picture>
          <p>{nodes.length ? "Double-click a connection to open it." : "Add your first server to get started."}</p>
          {nodes.length === 0 && (
            <button className="primary" onClick={() => create("ssh")}>
              New connection
            </button>
          )}
        </Workspace>
      </main>
      {menu && (
        <Menu key={menu.node?.id ?? menu.button} x={menu.x} y={menu.y} opener={menu.button && { plus, gear }[menu.button].current} onClose={() => setMenu(null)}>
          {menu.node && menu.node.kind !== "folder" && (
            <button role="menuitem" onClick={() => open(menu.node!)}>
              Connect
            </button>
          )}
          {/* Not for Telnet, where it would be typed at the login prompt. */}
          {menu.node?.kind === "ssh" && tasksFor(tasks, nodes, menu.node).length > 0 && (
            <button role="menuitem" onClick={() => setTaskMenu({ node: menu.node!, x: menu.x, y: menu.y })}>
              Connect and run task…
            </button>
          )}
          {(menu.button === "plus" || menu.node?.kind === "folder") && (
            <>
              <button role="menuitem" onClick={() => create("ssh")}>
                New connection
              </button>
              <button role="menuitem" onClick={() => create("folder")}>
                New folder
              </button>
            </>
          )}
          {menu.node && (
            <>
              <button role="menuitem" onClick={() => setEditing({ node: menu.node!, isNew: false })}>
                Edit
              </button>
              <button role="menuitem" onClick={() => setDeleting(menu.node)}>
                Delete
              </button>
            </>
          )}
          {menu.button === "gear" && (
            <>
              <button role="menuitem" title="RDM is Devolutions Remote Desktop Manager" onClick={() => picker.current!.click()}>
                Import from Royal TS, RDM or .rdp
              </button>
              <button role="menuitem" onClick={() => setManaging(true)}>
                Tasks
              </button>
              {vaultOpen && (
                <button role="menuitem" onClick={() => api.bitwardenLock()}>
                  Lock Bitwarden
                </button>
              )}
            </>
          )}
        </Menu>
      )}
      {taskMenu && (
        <Menu x={taskMenu.x} y={taskMenu.y} onClose={() => setTaskMenu(null)}>
          {tasksFor(tasks, nodes, taskMenu.node).map((task) => (
            <button key={task.id} role="menuitem" title={task.command} onClick={() => workspace.current!.openAndRun(taskMenu.node, task)}>
              {task.name}
            </button>
          ))}
        </Menu>
      )}
      {managing && (
        <TasksDialog
          tasks={tasks}
          places={nodes
            .filter((n) => n.kind === "folder" || hasTerminal(n.kind))
            .map((n) => ({ id: n.id, path: folderPath(n), folder: n.kind === "folder" }))
            .sort((a, b) => a.path.localeCompare(b.path, undefined, { numeric: true }))}
          onSave={(next) => commit(nodes, next)}
          onClose={() => setManaging(false)}
        />
      )}
      {editing && (
        <Editor
          node={editing.node}
          nodes={nodes}
          folderPath={folderPath}
          isNew={editing.isNew}
          onClose={() => setEditing(null)}
          onSave={async (node) => {
            await commit(editing.isNew ? [...nodes, node] : nodes.map((n) => (n.id === node.id ? node : n)));
            setSelected(node.id);
            setEditing(null);
          }}
        />
      )}
      {importing && (
        <ImportDialog
          files={importing}
          folders={nodes
            .filter((n) => n.kind === "folder")
            .map((n) => ({ id: n.id, path: folderPath(n) }))
            .sort((a, b) => a.path.localeCompare(b.path, undefined, { numeric: true }))}
          onCancel={() => setImporting(null)}
          onImport={async (added) => {
            await commit([...nodes, ...added]);
            setSelected(added[0].id);
            setImporting(null);
          }}
        />
      )}
      {deleting && (
        <Dialog
          title={`Delete "${deleting.name}"?`}
          onCancel={() => setDeleting(null)}
          onSubmit={async () => {
            setDeleting(null);
            try {
              await commit(
                nodes.filter((n) => !gone.has(n.id)).map((n) => (cutOff.includes(n) ? { ...n, jump: "" } : n)),
                tasks.filter((t) => !t.scope || !gone.has(t.scope)),
              );
              setSelected(null);
            } catch (e) {
              setError(String(e));
            }
          }}
        >
          {descendants(deleting.id).length > 0 && <p>This also deletes the {descendants(deleting.id).length} items inside it.</p>}
          {lostTasks.length > 0 && <p>Tasks that are only for it go too: {lostTasks.map((t) => t.name).join(", ")}.</p>}
          {cutOff.length > 0 && <p>It is the jump host of {cutOff.map((n) => n.name).join(", ")}, which will connect directly from then on.</p>}
          <footer>
            <button type="button" autoFocus onClick={() => setDeleting(null)}>
              Cancel
            </button>
            <button className="danger">Delete</button>
          </footer>
        </Dialog>
      )}
    </div>
  );
}
