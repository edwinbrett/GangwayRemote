import { useEffect, useState } from "react";
import * as api from "./api";
import { folderJump } from "./jump";
import { Dialog } from "./PromptDialog";

const KIND_LABEL: Record<api.Kind, string> = { folder: "Folder", rdp: "RDP", ssh: "SSH", telnet: "Telnet", vnc: "VNC" };

/** Every folder except the node itself and anything inside it. */
function folderChoices(nodes: api.Node[], self: string) {
  const inside = (id: string | null): boolean => {
    for (let at = id; at; at = nodes.find((n) => n.id === at)?.parentId ?? null) if (at === self) return true;
    return false;
  };
  return nodes.filter((n) => n.kind === "folder" && !inside(n.id));
}

export function Editor({ node, nodes, folderPath, isNew, onSave, onClose }: {
  node: api.Node;
  nodes: api.Node[];
  /** A node's name, with the folders it is in. */
  folderPath: (node: api.Node) => string;
  isNew: boolean;
  onSave: (node: api.Node) => Promise<void>;
  onClose: () => void;
}) {
  const [draft, setDraft] = useState(node);
  const [keySource, setKeySource] = useState<"none" | "agent" | "file">(node.credential.sshAgent ? "agent" : node.credential.privateKey ? "file" : "none");
  const [picking, setPicking] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const set = (change: Partial<api.Node>) => setDraft((d) => ({ ...d, ...change }));
  const setCredential = (change: Partial<api.Credential>) =>
    setDraft((d) => ({ ...d, credential: { ...d.credential, ...change } }));
  const { credential } = draft;
  const isFolder = draft.kind === "folder";
  const showKey = draft.kind === "ssh" || isFolder;
  const inherited = folderJump(nodes, draft);
  const servers = nodes
    .filter((n) => n.kind === "ssh" && n.id !== draft.id)
    .map((n) => ({ id: n.id, path: folderPath(n) }))
    .sort((a, b) => a.path.localeCompare(b.path, undefined, { numeric: true }));
  const showDomain = draft.kind === "rdp" || isFolder;

  const save = async () => {
    const agent = keySource === "agent";
    const credential = {
      ...draft.credential,
      sshAgent: agent,
      ...(!agent && { agentKey: "", agentKeyName: "" }),
      ...(keySource !== "file" && { privateKey: "" }),
    };
    try {
      const tunnels = draft.tunnels.map((t) => ({ ...t, host: t.host.trim() }));
      await onSave({ ...draft, tunnels, credential, name: draft.name.trim() || draft.host.trim(), host: draft.host.trim() });
    } catch (e) {
      setError(String(e));
    }
  };

  return (
    <Dialog title={`${isNew ? "New" : "Edit"} ${isFolder ? "folder" : "connection"}`} onCancel={onClose} onSubmit={save}>
      {!isFolder && (
        <fieldset className="segments">
          <legend>Type</legend>
          {(["rdp", "vnc", "ssh", "telnet"] as const).map((kind) => (
            <label key={kind}>
              <input type="radio" name="kind" checked={draft.kind === kind} onChange={() => set({ kind })} />
              {KIND_LABEL[kind]}
            </label>
          ))}
        </fieldset>
      )}
      {!isFolder && (
        <div className="row">
          <label className="grow">
            Host name or IP address
            <input required autoFocus spellCheck={false} value={draft.host} onChange={(e) => set({ host: e.target.value })} />
          </label>
          <label className="port">
            Port
            <input type="number" min={1} max={65535} placeholder={String(api.DEFAULT_PORT[draft.kind])} value={draft.port ?? ""} onChange={(e) => set({ port: e.target.value ? Number(e.target.value) : null })} />
          </label>
        </div>
      )}
      <div className="row">
        <label className="grow">
          Name
          <input required={isFolder} autoFocus={isFolder} placeholder={isFolder ? "" : draft.host} value={draft.name} onChange={(e) => set({ name: e.target.value })} />
        </label>
        <label className="grow">
          Folder
          <select value={draft.parentId ?? ""} onChange={(e) => set({ parentId: e.target.value || null })}>
            <option value="">Top level</option>
            {folderChoices(nodes, draft.id).map((f) => (
              <option key={f.id} value={f.id}>
                {f.name}
              </option>
            ))}
          </select>
        </label>
      </div>

      <label>
        Jump host
        {/* Without a folder there is nothing to inherit, so both ways to say "none" are the same. */}
        <select value={draft.jump ?? (draft.parentId ? "inherit" : "")} onChange={(e) => set({ jump: e.target.value === "inherit" ? null : e.target.value })}>
          {draft.parentId && <option value="inherit">Same as the folder ({inherited ? inherited.name : "none"})</option>}
          <option value="">None, connect directly</option>
          {servers.map((s) => (
            <option key={s.id} value={s.id}>
              {s.path}
            </option>
          ))}
        </select>
      </label>

      {draft.kind !== "telnet" && (
        <>
          <label>
            Credentials
            <select value={credential.mode} onChange={(e) => setCredential({ mode: e.target.value as api.CredentialMode })}>
              <option value="inherit">Use the folder's credentials</option>
              <option value="onepassword">1Password</option>
              <option value="prompt">Ask when connecting</option>
            </select>
          </label>
          {credential.mode === "onepassword" && (
            <button type="button" onClick={() => setPicking((p) => !p)}>
              {picking ? "Close 1Password list" : "Choose from 1Password…"}
            </button>
          )}
          {credential.mode === "onepassword" && picking && (
            <OnePasswordPicker
              onPick={(change) => {
                setCredential(change);
                // An item with only a password leaves the choice of key alone.
                if (change.privateKey) setKeySource("file");
                setPicking(false);
              }}
            />
          )}
          {credential.mode !== "inherit" && (
            <>
              <div className="row">
                <label className="grow">
                  {draft.kind === "vnc" ? "User name, if it has any" : "User name"}
                  <input autoComplete="off" spellCheck={false} value={credential.username} onChange={(e) => setCredential({ username: e.target.value })} />
                </label>
                {showDomain && (
                  <label className="grow">
                    Domain (RDP)
                    <input spellCheck={false} value={credential.domain} onChange={(e) => setCredential({ domain: e.target.value })} />
                  </label>
                )}
              </div>
              {credential.mode === "onepassword" && (
                <label>
                  Password reference
                  <input spellCheck={false} pattern="op://.+" title="A 1Password reference that starts with op://" placeholder="op://Vault/Item/password" value={credential.passwordRef} onChange={(e) => setCredential({ passwordRef: e.target.value })} />
                </label>
              )}
              {showKey && (
                <label>
                  SSH key
                  <select value={keySource} onChange={(e) => setKeySource(e.target.value as typeof keySource)}>
                    <option value="none">None</option>
                    <option value="agent">1Password SSH agent</option>
                    <option value="file">Private key file or reference</option>
                  </select>
                </label>
              )}
              {showKey && keySource === "agent" && <AgentKeyChoice credential={credential} onChange={setCredential} />}
              {showKey && keySource === "file" && (
                <label>
                  Private key
                  <input required spellCheck={false} placeholder="File path or op:// reference" value={credential.privateKey} onChange={(e) => setCredential({ privateKey: e.target.value })} />
                </label>
              )}
            </>
          )}
        </>
      )}
      {api.isDesktop(draft.kind) && (
        <label className="check">
          <input type="checkbox" checked={draft.shareClipboard} onChange={(e) => set({ shareClipboard: e.target.checked })} />
          Share the clipboard with this computer
        </label>
      )}
      {draft.kind === "vnc" && (
        <label className="check">
          <input type="checkbox" checked={draft.viewOnly} onChange={(e) => set({ viewOnly: e.target.checked })} />
          View only, without sending keys, mouse or clipboard
        </label>
      )}
      {draft.kind === "ssh" && <Tunnels tunnels={draft.tunnels} onChange={(tunnels) => set({ tunnels })} />}
      {!isFolder && (
        <label className="check">
          <input type="checkbox" checked={draft.autoReconnect} onChange={(e) => set({ autoReconnect: e.target.checked })} />
          Reconnect by itself if the connection drops
        </label>
      )}
      <label>
        Notes
        <textarea rows={2} value={draft.notes} onChange={(e) => set({ notes: e.target.value })} />
      </label>
      {error && (
        <p className="warning" role="alert">
          {error}
        </p>
      )}
      <footer>
        <button type="button" onClick={onClose}>
          Cancel
        </button>
        <button className="primary">Save</button>
      </footer>
    </Dialog>
  );
}

function Tunnels({ tunnels, onChange }: { tunnels: api.Tunnel[]; onChange: (tunnels: api.Tunnel[]) => void }) {
  const set = (index: number, change: Partial<api.Tunnel>) => onChange(tunnels.map((t, i) => (i === index ? { ...t, ...change } : t)));
  // Zero stands for a port that hasn't been filled in.
  const port = (label: string, index: number, key: "localPort" | "port") => (
    <input type="number" className="port" required min={1} max={65535} aria-label={label} placeholder="Port" value={tunnels[index][key] || ""} onChange={(e) => set(index, { [key]: Number(e.target.value) })} />
  );
  return (
    <fieldset className="tunnels">
      <legend>Tunnels</legend>
      <p className="muted">While connected, a port on this computer leads to a place the server can reach.</p>
      {tunnels.map((tunnel, i) => (
        <div className="row" key={i}>
          {port("Port on this computer", i, "localPort")}
          <span aria-hidden="true">→</span>
          <input className="grow" required spellCheck={false} aria-label="Host, as the server sees it" placeholder="Host, as the server sees it" value={tunnel.host} onChange={(e) => set(i, { host: e.target.value })} />
          {port("Port there", i, "port")}
          <button type="button" aria-label={`Remove tunnel ${i + 1}`} onClick={() => onChange(tunnels.filter((_, at) => at !== i))}>
            ×
          </button>
        </div>
      ))}
      <button type="button" onClick={() => onChange([...tunnels, { localPort: 0, host: "localhost", port: 0 }])}>
        Add tunnel
      </button>
    </fieldset>
  );
}

function AgentKeyChoice({ credential, onChange }: { credential: api.Credential; onChange: (change: Partial<api.Credential>) => void }) {
  const [keys, setKeys] = useState<api.AgentKey[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [tries, setTries] = useState(0);

  useEffect(() => {
    let current = true;
    setError(null);
    api.agentKeys().then(
      (found) => current && setKeys(found),
      (e) => current && setError(String(e)),
    );
    return () => {
      current = false;
    };
  }, [tries]);

  const { agentKey, agentKeyName } = credential;
  const missing = agentKey && !keys?.some((k) => k.fingerprint === agentKey);
  return (
    <>
      <label>
        Key in 1Password
        <select
          value={agentKey}
          onChange={(e) => onChange({ agentKey: e.target.value, agentKeyName: keys?.find((k) => k.fingerprint === e.target.value)?.name ?? (e.target.value && agentKeyName) })}
        >
          <option value="">Any key the server accepts</option>
          {missing && <option value={agentKey}>{agentKeyName + (keys ? " (not in the agent)" : "")}</option>}
          {keys?.map((k) => (
            <option key={k.fingerprint} value={k.fingerprint}>
              {k.name || k.fingerprint}
            </option>
          ))}
        </select>
      </label>
      {keys?.length === 0 && <p className="muted">The agent offered no keys. Unlock 1Password, then open this again.</p>}
      {error && (
        <>
          <p className="warning" role="alert">
            {error}
          </p>
          <button type="button" onClick={() => setTries((n) => n + 1)}>
            Try again
          </button>
        </>
      )}
    </>
  );
}

function OnePasswordPicker({ onPick }: { onPick: (change: Partial<api.Credential>) => void }) {
  const [vaults, setVaults] = useState<api.OpEntry[] | null>(null);
  const [vault, setVault] = useState("");
  const [items, setItems] = useState<api.OpItem[]>([]);
  const [filter, setFilter] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const run = async (work: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try {
      await work();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  const pick = (item: string) =>
    run(async () => {
      const fields = await api.opFields(vault, item);
      const username = fields.find((f) => f.purpose === "USERNAME") ?? fields.find((f) => f.label === "username");
      const password = fields.find((f) => f.purpose === "PASSWORD") ?? fields.find((f) => f.label === "password");
      const key = fields.find((f) => f.type === "SSHKEY");
      if (!password && !key) throw new Error("That item has no password or SSH key.");
      onPick({
        ...(username && { username: username.reference }),
        passwordRef: password?.reference ?? "",
        ...(key && { privateKey: `${key.reference}?ssh-format=openssh` }),
      });
    });

  const shown = items.filter((i) => i.title.toLowerCase().includes(filter.toLowerCase()));
  return (
    <div className="picker">
      {!vaults ? (
        <button type="button" disabled={busy} onClick={() => run(async () => setVaults(await api.opVaults()))}>
          {busy ? "Waiting for 1Password…" : "Unlock and list vaults"}
        </button>
      ) : (
        <div className="row">
          <select
            aria-label="Vault"
            value={vault}
            onChange={(e) => {
              const id = e.target.value;
              setVault(id);
              setItems([]);
              if (id) run(async () => setItems(await api.opItems(id)));
            }}
          >
            <option value="">Choose a vault</option>
            {vaults.map((v) => (
              <option key={v.id} value={v.id}>
                {v.name}
              </option>
            ))}
          </select>
          <input aria-label="Filter items" placeholder="Filter items" value={filter} onChange={(e) => setFilter(e.target.value)} />
        </div>
      )}
      {vault && (
        <ul>
          {shown.map((i) => (
            <li key={i.id}>
              <button type="button" disabled={busy} onClick={() => pick(i.id)}>
                {i.title}
              </button>
            </li>
          ))}
          {!busy && !error && shown.length === 0 && <li className="muted">No matching items.</li>}
        </ul>
      )}
      {error && (
        <p className="warning" role="alert">
          {error}
        </p>
      )}
    </div>
  );
}
