import { useEffect, useMemo, useRef, useState } from "react";
import * as api from "./api";
import { Editor } from "./Editor";
import { Dialog } from "./PromptDialog";
import { SessionView, type SessionState } from "./SessionView";

interface Tab {
  id: string;
  node: api.Node;
  state: SessionState;
}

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
  const [tabs, setTabs] = useState<Tab[]>([]);
  const [activeTab, setActiveTab] = useState<string | null>(null);
  const search = useRef<HTMLInputElement>(null);

  useEffect(() => {
    api.loadDocument().then(setDocument, (e) => setError(String(e)));
  }, []);

  const nodes = document?.nodes ?? [];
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

  const commit = async (next: api.Node[]) => {
    const updated = { version: document!.version, nodes: next };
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
    const tab: Tab = { id: crypto.randomUUID(), node, state: "connecting" };
    setTabs((all) => [...all, tab]);
    setActiveTab(tab.id);
  };

  const closeTab = (id: string) => {
    const index = tabs.findIndex((t) => t.id === id);
    const rest = tabs.filter((t) => t.id !== id);
    setTabs(rest);
    if (activeTab === id) setActiveTab(rest[Math.min(index, rest.length - 1)]?.id ?? null);
  };

  const create = (kind: api.Kind) => {
    const parent = selectedNode?.kind === "folder" ? selectedNode.id : (selectedNode?.parentId ?? null);
    setEditing({ node: api.newNode(kind, parent), isNew: true });
  };

  const descendants = (id: string): string[] =>
    nodes.filter((n) => n.parentId === id).flatMap((n) => [n.id, ...descendants(n.id)]);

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
            aria-label="Search connections"
            placeholder="Search connections"
            value={filter}
            onChange={(e) => setFilter(e.target.value)}
            onKeyDown={(e) => e.key === "Enter" && rows[0] && filter && open(rows[0].node)}
          />
          <button onClick={() => create("ssh")}>New connection</button>
          <button onClick={() => create("folder")}>New folder</button>
        </div>
        <div className="tree" role="tree" aria-label="Connections" tabIndex={0} onKeyDown={treeKey} aria-activedescendant={selected ? `node-${selected}` : undefined}>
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
              title={node.host || node.name}
              onClick={() => {
                setSelected(node.id);
                if (node.kind === "folder") toggle(node.id);
              }}
              onDoubleClick={() => node.kind !== "folder" && open(node)}
            >
              <span className="kind">{node.kind === "folder" ? (collapsed.has(node.id) ? "▸" : "▾") : node.kind === "telnet" ? "TEL" : node.kind.toUpperCase()}</span>
              <span className="name">{node.name}</span>
            </div>
          ))}
          {rows.length === 0 && <p className="muted">{filter ? "No connections match." : "No connections yet."}</p>}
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
        {tabs.length > 0 && (
          <div className="tabs" role="tablist" aria-label="Sessions">
            {tabs.map((tab) => (
              <div key={tab.id} className={`tab ${tab.state}`} data-active={tab.id === activeTab}>
                <button role="tab" aria-selected={tab.id === activeTab} onClick={() => setActiveTab(tab.id)} onAuxClick={(e) => e.button === 1 && closeTab(tab.id)}>
                  <span className="dot" aria-label={tab.state} />
                  {tab.node.name}
                </button>
                <button className="close" aria-label={`Close ${tab.node.name}`} onClick={() => closeTab(tab.id)}>
                  ×
                </button>
              </div>
            ))}
          </div>
        )}
        <div className="sessions">
          {tabs.map((tab) => (
            <SessionView
              key={tab.id}
              node={tab.node}
              active={tab.id === activeTab}
              onState={(state) => setTabs((all) => all.map((t) => (t.id === tab.id ? { ...t, state } : t)))}
            />
          ))}
          {tabs.length === 0 && (
            <div className="empty">
              <p>{nodes.length ? "Double-click a connection to open it." : "Add your first server to get started."}</p>
              {nodes.length === 0 && (
                <button className="primary" onClick={() => create("ssh")}>
                  New connection
                </button>
              )}
            </div>
          )}
        </div>
      </main>
      {editing && (
        <Editor
          node={editing.node}
          nodes={nodes}
          isNew={editing.isNew}
          onClose={() => setEditing(null)}
          onSave={async (node) => {
            await commit(editing.isNew ? [...nodes, node] : nodes.map((n) => (n.id === node.id ? node : n)));
            setSelected(node.id);
            setEditing(null);
          }}
        />
      )}
      {deleting && (
        <Dialog
          title={`Delete "${deleting.name}"?`}
          onCancel={() => setDeleting(null)}
          onSubmit={async () => {
            const gone = new Set([deleting.id, ...descendants(deleting.id)]);
            setDeleting(null);
            try {
              await commit(nodes.filter((n) => !gone.has(n.id)));
              setSelected(null);
            } catch (e) {
              setError(String(e));
            }
          }}
        >
          {descendants(deleting.id).length > 0 && <p>This also deletes the {descendants(deleting.id).length} items inside it.</p>}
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
