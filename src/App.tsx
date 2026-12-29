import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import * as api from "./api";
import { AppearanceDialog } from "./AppearanceDialog";
import { useDark } from "./appearance";
import logoOnDark from "./assets/logo-on-dark.svg";
import logoOnLight from "./assets/logo-on-light.svg";
import { Editor } from "./Editor";
import { ImportDialog, readFiles, type ReadFile } from "./ImportDialog";
import { jumpOf } from "./jump";
import { KindIcon } from "./KindIcon";
import { Menu } from "./Menu";
import { Dialog } from "./PromptDialog";
import { looksLikeAddress, parseAddress, shortAddress, type QuickKind } from "./quick";
import { FoldersDialog } from "./FoldersDialog";
import { useRecent } from "./recent";
import { RecentList } from "./RecentList";
import { describe, summarize, useSessions, type OpenSession } from "./sessions";
import { fieldLabel, fieldValue, homeOf, rebase } from "./shared";
import { ClashDialog, OpenSharedDialog, PersonalDialog, ShareDialog, SharedSettingsDialog, UnlockDialog } from "./SharedDialogs";
import { hasTerminal, tasksFor } from "./tasks";
import { TasksDialog } from "./TasksDialog";
import { Workspace, type WorkspaceHandle } from "./Workspace";

const byName = (a: api.Node, b: api.Node) =>
  Number(b.kind === "folder") - Number(a.kind === "folder") || a.name.localeCompare(b.name, undefined, { numeric: true });

const NO_NODES: api.Node[] = [];
const NO_FILES: api.SharedFile[] = [];
const RECENT_SHOWN = 5;

/** How a shared folder is doing, next to its name. */
function SharedMark({ file }: { file: api.SharedFile }) {
  const text = file.locked ? "Locked" : file.newPassword ? "New password" : file.problem ? "Offline" : file.unsent ? "Saving" : "Shared";
  return (
    <span className="mark" data-problem={!!file.problem} title={file.problem ?? file.path}>
      {text}
    </span>
  );
}

/** Whether it has sessions, or a closed folder does. */
function SessionMark({ sessions, inside }: { sessions: OpenSession[]; inside: boolean }) {
  const summary = summarize(sessions);
  if (!summary) return null;
  const text = describe(summary, inside);
  return (
    <span className={`open ${summary.state}`} title={text}>
      {summary.open > 1 && <span aria-hidden="true">{summary.open}</span>}
      <span className="dot" role="img" aria-label={text} />
    </span>
  );
}

export function App() {
  const [library, setLibrary] = useState<api.Library | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [selected, setSelected] = useState<string | null>(null);
  const [collapsed, setCollapsed] = useState<Set<string>>(new Set());
  const [filter, setFilter] = useState("");
  /** `seen` is what someone else made of it meanwhile, once the user has been told. */
  const [editing, setEditing] = useState<{ node: api.Node; isNew: boolean; seen?: api.Node } | null>(null);
  const [sharing, setSharing] = useState<{ kind: "share"; folder: api.Node; isNew: boolean } | { kind: "open" | "clashes" } | { kind: "unlock" | "settings" | "personal"; id: string } | null>(null);
  const [lending, setLending] = useState<api.Node | null>(null);
  const [deleting, setDeleting] = useState<api.Node | null>(null);
  const [importing, setImporting] = useState<ReadFile[] | null>(null);
  /** For a row of the list, or for the button that opened it. */
  const [menu, setMenu] = useState<{ node: api.Node | null; button?: "plus" | "gear"; x: number; y: number } | null>(null);
  const [taskMenu, setTaskMenu] = useState<{ node: api.Node; x: number; y: number } | null>(null);
  const [managing, setManaging] = useState(false);
  const [styling, setStyling] = useState(false);
  const dark = useDark();
  const sessions = useSessions();
  const opened = useRecent();
  const [vaultOpen, setVaultOpen] = useState(false);
  const plus = useRef<HTMLButtonElement>(null);
  const gear = useRef<HTMLButtonElement>(null);
  const picker = useRef<HTMLInputElement>(null);
  const workspace = useRef<WorkspaceHandle>(null);
  const search = useRef<HTMLInputElement>(null);

  useEffect(() => {
    // Before loading, so that nothing is missed in between.
    const unlisten = api.onLibrary(update);
    api.loadLibrary().then(update, (e) => setError(String(e)));
    return () => void unlisten.then((stop) => stop());
  }, []);

  /** News can overtake the answer to something that was asked earlier. */
  const update = (next: api.Library) => setLibrary((old) => (old && old.serial > next.serial ? old : next));

  const document = library?.document;
  const nodes = document?.nodes ?? NO_NODES;
  const tasks = document?.tasks ?? [];
  const files = library?.shared ?? NO_FILES;
  const shared = useMemo(() => new Set(files.map((f) => f.id)), [files]);
  const fileOf = (id: string | null | undefined) => files.find((f) => f.id === id);
  /** Together with the folders that are locked, of which only the name is known. */
  const listed = useMemo(() => [...nodes, ...files.filter((f) => f.locked).map((f) => ({ ...api.newNode("folder", null), id: f.id, name: f.name }))], [nodes, files]);
  /** Without those that were deleted, or are in a locked folder. */
  const recent = opened
    .flatMap(({ id, at }) => {
      const node = nodes.find((n) => n.id === id);
      return node ? [{ node, at }] : [];
    })
    .slice(0, RECENT_SHOWN);
  const clashes = files.reduce((n, f) => n + f.clashes.length, 0);
  const selectedNode = listed.find((n) => n.id === selected);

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
      for (const node of listed.filter((n) => n.parentId === parent).sort(byName)) {
        out.push({ node, depth });
        if (node.kind === "folder" && !collapsed.has(node.id)) walk(node.id, depth + 1);
      }
    };
    walk(null, 0);
    return out;
  }, [nodes, listed, filter, collapsed]);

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
    update(await api.saveLibrary(document!, { version: document!.version, nodes: next, tasks: nextTasks }));
  };

  /** Someone who shares the folder may have changed or deleted it since the editor opened. */
  const saveEdited = async (node: api.Node) => {
    const now = nodes.find((n) => n.id === node.id);
    if (editing!.isNew || !now) return commit([...nodes, node]);
    const edit = rebase(editing!.node, node, now);
    const news = edit.clashes.filter((field) => rebase(editing!.node, node, editing!.seen ?? editing!.node).clashes.indexOf(field) < 0);
    if (news.length) {
      setEditing({ ...editing!, seen: now });
      throw `Someone else has just changed this: ${news.map((f) => `${fieldLabel(f)} is now "${fieldValue(f, now[f], nodes)}"`).join(", ")}. Save again to use yours instead.`;
    }
    await commit(nodes.map((n) => (n.id === node.id ? edit.node : n)));
  };

  const closeSharing = useCallback(() => setSharing(null), []);
  const shareDone = (next: api.Library) => {
    update(next);
    setSharing(null);
    const added = next.shared.find((f) => !f.locked && fileOf(f.id)?.locked !== false);
    if (added) setSelected(added.id);
  };

  const toggle = (id: string) =>
    setCollapsed((old) => {
      const next = new Set(old);
      if (!next.delete(id)) next.add(id);
      return next;
    });

  const open = (node: api.Node) => {
    if (fileOf(node.id)?.locked) return setSharing({ kind: "unlock", id: node.id });
    if (node.kind === "folder") return toggle(node.id);
    workspace.current!.open(node);
  };

  const create = (kind: api.Kind) => {
    const at = selectedNode && !fileOf(selectedNode.id)?.locked ? selectedNode : undefined;
    const parent = at?.kind === "folder" ? at.id : (at?.parentId ?? null);
    setEditing({ node: api.newNode(kind, parent), isNew: true });
  };

  /** A shared folder isn't deleted, as others use it too. */
  const remove = (node: api.Node) => (shared.has(node.id) ? setSharing({ kind: "settings", id: node.id }) : setDeleting(node));
  const edit = (node: api.Node) => (fileOf(node.id)?.locked ? setSharing({ kind: "unlock", id: node.id }) : setEditing({ node, isNew: false }));

  const descendants = (id: string): string[] =>
    nodes.filter((n) => n.parentId === id).flatMap((n) => [n.id, ...descendants(n.id)]);

  /** Of a connection, or of all in a folder that doesn't show them. */
  const sessionsOf = (node: api.Node) => {
    if (!sessions.length || (node.kind === "folder" && !collapsed.has(node.id))) return [];
    const ids = node.kind === "folder" ? descendants(node.id) : [node.id];
    return sessions.filter((s) => ids.includes(s.node));
  };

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
      ArrowRight: () => node && collapsed.has(node.id) && !fileOf(node.id)?.locked && toggle(node.id),
      ArrowLeft: () => {
        if (node?.kind === "folder" && !collapsed.has(node.id) && !fileOf(node.id)?.locked) toggle(node.id);
        else if (node?.parentId) setSelected(node.parentId);
      },
      Enter: () => node && open(node),
      F2: () => node && edit(node),
      Delete: () => node && remove(node),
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
          <button ref={gear} className="icon" aria-label="Import, tasks and appearance" title="Import, tasks and appearance" aria-haspopup="menu" aria-expanded={menu?.button === "gear"} onClick={() => buttonMenu("gear")}>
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
                <KindIcon kind={kind} />
                <span className="name">
                  {address.username && `${address.username}@`}
                  {address.host}
                  {address.port !== null && ` port ${address.port}`}
                </span>
              </button>
            ))}
          </div>
        )}
        {clashes > 0 && (
          <button className="clash" onClick={() => setSharing({ kind: "clashes" })}>
            {clashes === 1 ? "1 change clashes" : `${clashes} changes clash`} with someone else's
          </button>
        )}
        <div className="tree" role="tree" aria-label="Connections" tabIndex={0} onKeyDown={treeKey} onContextMenu={nodeMenu} aria-activedescendant={selected ? `node-${selected}` : undefined}>
          {rows.map(({ node, depth }) => (
            <div
              key={node.id}
              id={`node-${node.id}`}
              role="treeitem"
              aria-level={depth + 1}
              aria-selected={node.id === selected}
              aria-expanded={node.kind === "folder" ? !collapsed.has(node.id) && !fileOf(node.id)?.locked : undefined}
              className={`node ${node.kind}`}
              data-connected={node.kind !== "folder" && summarize(sessionsOf(node))?.state === "connected"}
              style={{ paddingLeft: 10 + depth * 16 }}
              title={(node.host || node.name) + (node.kind !== "folder" && jumpOf(nodes, node) ? ` through ${jumpOf(nodes, node)!.name}` : "")}
              onClick={() => {
                setSelected(node.id);
                if (node.kind === "folder") open(node);
              }}
              onDoubleClick={() => node.kind !== "folder" && open(node)}
            >
              {node.kind === "folder" ? <span className="kind">{collapsed.has(node.id) || fileOf(node.id)?.locked ? "▸" : "▾"}</span> : <KindIcon kind={node.kind} />}
              <span className="name">{node.name}</span>
              {fileOf(node.id) && <SharedMark file={fileOf(node.id)!} />}
              <SessionMark sessions={sessionsOf(node)} inside={node.kind === "folder"} />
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
            {fileOf(selectedNode.id)?.locked ? (
              <button className="primary" onClick={() => open(selectedNode)}>
                Unlock
              </button>
            ) : (
              <button onClick={() => edit(selectedNode)}>Edit</button>
            )}
            {shared.has(selectedNode.id) ? <button onClick={() => remove(selectedNode)}>Sharing</button> : <button onClick={() => remove(selectedNode)}>Delete</button>}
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
          <img className="logo" src={dark ? logoOnDark : logoOnLight} alt="Gangway Remote" />
          {recent.length > 0 ? (
            <RecentList
              items={recent}
              mark={(node) => <SessionMark sessions={sessionsOf(node)} inside={false} />}
              onOpen={open}
              onMenu={(node, x, y) => {
                setSelected(node.id);
                setMenu({ node, x, y });
              }}
            />
          ) : (
            <p>{nodes.length ? "Double-click a connection to open it." : "Add your first server to get started."}</p>
          )}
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
          {(menu.button === "plus" || (menu.node?.kind === "folder" && !fileOf(menu.node.id)?.locked)) && (
            <>
              <button role="menuitem" onClick={() => create("ssh")}>
                New connection
              </button>
              <button role="menuitem" onClick={() => create("folder")}>
                New folder
              </button>
            </>
          )}
          {menu.button === "plus" && (
            <>
              <button role="menuitem" className="after" onClick={() => setSharing({ kind: "share", folder: api.newNode("folder", null), isNew: true })}>
                New shared folder
              </button>
              <button role="menuitem" onClick={() => setSharing({ kind: "open" })}>
                Open shared folder
              </button>
            </>
          )}
          {menu.node && fileOf(menu.node.id) && (
            <>
              {(fileOf(menu.node.id)!.locked || fileOf(menu.node.id)!.newPassword) && (
                <button role="menuitem" onClick={() => setSharing({ kind: "unlock", id: menu.node!.id })}>
                  {fileOf(menu.node.id)!.locked ? "Unlock" : "Enter new password"}
                </button>
              )}
              {!fileOf(menu.node.id)!.locked && (
                <button role="menuitem" onClick={() => edit(menu.node!)}>
                  Edit
                </button>
              )}
              <button role="menuitem" onClick={() => setSharing({ kind: "settings", id: menu.node!.id })}>
                Sharing
              </button>
            </>
          )}
          {menu.node && menu.node.kind !== "telnet" && menu.node.kind !== "serial" && homeOf(nodes, shared, menu.node.id) && !fileOf(menu.node.id)?.locked && (
            <button role="menuitem" onClick={() => setSharing({ kind: "personal", id: menu.node!.id })}>
              My sign-in
            </button>
          )}
          {menu.node?.kind === "rdp" && (
            <button role="menuitem" onClick={() => setLending(menu.node!)}>
              Local folders
            </button>
          )}
          {menu.node && !fileOf(menu.node.id) && (
            <>
              {menu.node.kind === "folder" && !homeOf(nodes, shared, menu.node.id) && (
                <button role="menuitem" onClick={() => setSharing({ kind: "share", folder: menu.node!, isNew: false })}>
                  Share with others
                </button>
              )}
              <button role="menuitem" onClick={() => edit(menu.node!)}>
                Edit
              </button>
              <button role="menuitem" onClick={() => remove(menu.node!)}>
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
              <button role="menuitem" onClick={() => setStyling(true)}>
                Appearance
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
      {styling && <AppearanceDialog onClose={() => setStyling(false)} />}
      {lending && <FoldersDialog node={lending} onClose={() => setLending(null)} />}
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
          shared={shared}
          personal={!!library?.personal[editing.node.id]}
          folderPath={folderPath}
          isNew={editing.isNew}
          onClose={() => setEditing(null)}
          onSave={async (node) => {
            await saveEdited(node);
            setSelected(node.id);
            setEditing(null);
          }}
        />
      )}
      {sharing?.kind === "share" && <ShareDialog folder={sharing.folder} isNew={sharing.isNew} onClose={() => setSharing(null)} onDone={shareDone} />}
      {sharing?.kind === "open" && <OpenSharedDialog onClose={() => setSharing(null)} onDone={shareDone} />}
      {sharing?.kind === "clashes" && <ClashDialog files={files} nodes={nodes} onChange={update} onClose={closeSharing} />}
      {sharing?.kind === "unlock" && fileOf(sharing.id) && <UnlockDialog file={fileOf(sharing.id)!} onClose={() => setSharing(null)} onDone={shareDone} />}
      {sharing?.kind === "personal" && nodes.some((n) => n.id === sharing.id) && (
        <PersonalDialog node={nodes.find((n) => n.id === sharing.id)!} own={library?.personal[sharing.id]} isRoot={shared.has(sharing.id)} onClose={() => setSharing(null)} onDone={(next) => (update(next), setSharing(null))} />
      )}
      {sharing?.kind === "settings" && fileOf(sharing.id) && <SharedSettingsDialog file={fileOf(sharing.id)!} onClose={() => setSharing(null)} onChange={update} />}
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
