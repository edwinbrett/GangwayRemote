import { useEffect, useState } from "react";
import * as api from "./api";
import { folderGateway, folderJump } from "./jump";
import { Dialog } from "./PromptDialog";
import { shortAddress, webAddress } from "./quick";
import { homeOf } from "./shared";

const KIND_LABEL: Record<api.Kind, string> = { folder: "Folder", rdp: "RDP", ssh: "SSH", telnet: "Telnet", vnc: "VNC", serial: "Serial", web: "Web", powershell: "PowerShell", hyperv: "Hyper-V", services: "Services", events: "Events" };

const MANAGERS: Record<api.Manager, { name: string; scheme: string; example: string }> = {
  onepassword: { name: "1Password", scheme: "op://", example: "op://Vault/Item/password" },
  bitwarden: { name: "Bitwarden", scheme: "bw://", example: "Choose an item to fill this in" },
};
const isManager = (value: string): value is api.Manager => value in MANAGERS;

type KeySource = "none" | "file" | api.Manager;
export const keySourceOf = (c: api.Credential): KeySource => (c.sshAgent ? c.agentApp : c.privateKey ? "file" : "none");
/** Leaves out what belongs to a choice of key that wasn't made. */
export const withKey = (credential: api.Credential, keySource: KeySource): api.Credential => {
  const agent = isManager(keySource);
  return {
    ...credential,
    sshAgent: agent,
    agentApp: agent ? keySource : "onepassword",
    ...(!agent && { agentKey: "", agentKeyName: "" }),
    ...(keySource !== "file" && { privateKey: "" }),
  };
};

export function CredentialFields({ label = "Credentials", kind, credential, inherit, keySource, onChange, onKeySource }: {
  label?: string;
  kind: api.Kind;
  credential: api.Credential;
  /** What it is called to set nothing here. */
  inherit: string;
  keySource: KeySource;
  onChange: (change: Partial<api.Credential>) => void;
  onKeySource: (source: KeySource) => void;
}) {
  const [picking, setPicking] = useState(false);
  const isFolder = kind === "folder";
  const isWeb = kind === "web";
  const isManaged = api.isManaged(kind);
  const showKey = kind === "ssh" || isFolder;
  const showDomain = kind === "rdp" || isManaged || isFolder;
  const manager = isManager(credential.mode) ? MANAGERS[credential.mode] : null;
  /** References to another password manager would be left behind unseen. */
  const setMode = (mode: api.CredentialMode) => {
    const others = isManager(mode) ? Object.entries(MANAGERS).filter(([id]) => id !== mode).map(([, m]) => m.scheme) : [];
    const keep = (value: string) => (others.some((scheme) => value.startsWith(scheme)) ? "" : value);
    onChange({ mode, username: keep(credential.username), passwordRef: keep(credential.passwordRef), privateKey: keep(credential.privateKey) });
    setPicking(false);
  };
  const pick = (change: Partial<api.Credential>) => {
    onChange(change);
    // An item with only a password leaves the choice of key alone.
    if (change.privateKey) onKeySource("file");
    setPicking(false);
  };
  return (
    <>
      <label>
        {label}
        <select value={credential.mode} onChange={(e) => setMode(e.target.value as api.CredentialMode)}>
          <option value="inherit">{inherit}</option>
          <option value="onepassword">1Password</option>
          <option value="bitwarden">Bitwarden</option>
          <option value="prompt">{isWeb ? "Type them in the page" : "Ask when connecting"}</option>
        </select>
      </label>
      {manager && (
        <button type="button" onClick={() => setPicking((p) => !p)}>
          {picking ? `Close ${manager.name} list` : `Choose from ${manager.name}…`}
        </button>
      )}
      {credential.mode === "onepassword" && picking && <OnePasswordPicker onPick={pick} />}
      {credential.mode === "bitwarden" && picking && <BitwardenPicker onPick={pick} />}
      {isWeb && manager && <p className="muted">Fill sign-in, above the page, puts them into its form.</p>}
      {credential.mode !== "inherit" && !(isWeb && !manager) && (
        <>
          <div className="row">
            <label className="grow">
              {kind === "vnc" ? "User name, if it has any" : isManaged ? "User name, or empty for your own" : "User name"}
              <input autoComplete="off" spellCheck={false} value={credential.username} onChange={(e) => onChange({ username: e.target.value })} />
            </label>
            {showDomain && (
              <label className="grow">
                {isFolder ? "Domain (Windows)" : "Domain"}
                <input spellCheck={false} value={credential.domain} onChange={(e) => onChange({ domain: e.target.value })} />
              </label>
            )}
          </div>
          {manager && (
            <label>
              Password reference
              <input spellCheck={false} pattern={`${manager.scheme}.+`} title={`A ${manager.name} reference that starts with ${manager.scheme}`} placeholder={manager.example} value={credential.passwordRef} onChange={(e) => onChange({ passwordRef: e.target.value })} />
            </label>
          )}
          {showKey && (
            <label>
              SSH key
              <select
                value={keySource}
                onChange={(e) => {
                  onKeySource(e.target.value as typeof keySource);
                  onChange({ agentKey: "", agentKeyName: "" });
                }}
              >
                <option value="none">None</option>
                <option value="onepassword">1Password SSH agent</option>
                <option value="bitwarden">Bitwarden SSH agent</option>
                <option value="file">Private key file or reference</option>
              </select>
            </label>
          )}
          {showKey && isManager(keySource) && <AgentKeyChoice key={keySource} app={keySource} credential={credential} onChange={onChange} />}
          {showKey && keySource === "file" && (
            <label>
              Private key
              <input required spellCheck={false} placeholder={`File path or ${manager?.scheme ?? "op://"} reference`} value={credential.privateKey} onChange={(e) => onChange({ privateKey: e.target.value })} />
            </label>
          )}
        </>
      )}
    </>
  );
}

/** Every folder except the node itself and anything inside it. */
function folderChoices(nodes: api.Node[], self: string) {
  const inside = (id: string | null): boolean => {
    for (let at = id; at; at = nodes.find((n) => n.id === at)?.parentId ?? null) if (at === self) return true;
    return false;
  };
  return nodes.filter((n) => n.kind === "folder" && !inside(n.id));
}

export function Editor({ node, nodes, shared, personal, folderPath, isNew, onSave, onClose }: {
  node: api.Node;
  nodes: api.Node[];
  /** Ids of the folders that are shared with others. */
  shared: Set<string>;
  /** Whether this computer signs in to it in its own way. */
  personal: boolean;
  /** A node's name, with the folders it is in. */
  folderPath: (node: api.Node) => string;
  isNew: boolean;
  onSave: (node: api.Node) => Promise<void>;
  onClose: () => void;
}) {
  const [draft, setDraft] = useState(node);
  const [keySource, setKeySource] = useState(() => keySourceOf(node.credential));
  const [gatewayOn, setGatewayOn] = useState(!!node.gateway?.host);
  const [error, setError] = useState<string | null>(null);
  const set = (change: Partial<api.Node>) => setDraft((d) => ({ ...d, ...change }));
  const setCredential = (change: Partial<api.Credential>) =>
    setDraft((d) => ({ ...d, credential: { ...d.credential, ...change } }));
  const { credential } = draft;
  const isFolder = draft.kind === "folder";
  const isSerial = draft.kind === "serial";
  const isWeb = draft.kind === "web";
  const isManaged = api.isManaged(draft.kind);
  const inherited = folderJump(nodes, draft);
  const { gateway } = draft;
  const home = shared.has(draft.id) ? draft.id : homeOf(nodes, shared, draft.parentId);
  const servers = nodes
    // Others can't use a jump host that isn't in the same shared folder.
    .filter((n) => n.kind === "ssh" && n.id !== draft.id && homeOf(nodes, shared, n.id) === home)
    .map((n) => ({ id: n.id, path: folderPath(n) }))
    .sort((a, b) => a.path.localeCompare(b.path, undefined, { numeric: true }));

  const save = async () => {
    const credential = withKey(draft.credential, keySource);
    const gateway = draft.gateway && { ...draft.gateway, host: draft.gateway.host.trim() };
    try {
      const tunnels = draft.tunnels.map((t) => ({ ...t, host: t.host.trim() }));
      const host = isWeb ? webAddress(draft.host) : draft.host.trim();
      await onSave({ ...draft, tunnels, credential, gateway, name: draft.name.trim() || (isWeb ? shortAddress(host) : host), host });
    } catch (e) {
      setError(String(e));
    }
  };

  return (
    <Dialog title={`${isNew ? "New" : "Edit"} ${isFolder ? "folder" : "connection"}`} onCancel={onClose} onSubmit={save}>
      {!isFolder && (
        <fieldset className="segments">
          <legend>Type</legend>
          {(["rdp", "vnc", "ssh", "telnet", "serial", "web", "powershell", "hyperv", "services", "events"] as const).map((kind) => (
            <label key={kind}>
              <input type="radio" name="kind" checked={draft.kind === kind} onChange={() => set({ kind })} />
              {KIND_LABEL[kind]}
            </label>
          ))}
        </fieldset>
      )}
      {isSerial && <SerialPort name={draft.host} serial={draft.serial} onName={(host) => set({ host })} onChange={(change) => set({ serial: { ...draft.serial, ...change } })} />}
      {isWeb && (
        <label>
          Address
          <input required autoFocus spellCheck={false} placeholder="https://router.example.com" value={draft.host} onChange={(e) => set({ host: e.target.value })} />
        </label>
      )}
      {!isFolder && !isSerial && !isWeb && (
        <div className="row">
          <label className="grow">
            Host name or IP address
            <input required autoFocus spellCheck={false} placeholder={isManaged ? "localhost for this computer" : ""} value={draft.host} onChange={(e) => set({ host: e.target.value })} />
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
          <input required={isFolder} autoFocus={isFolder} placeholder={isFolder ? "" : isWeb ? shortAddress(draft.host) : draft.host} value={draft.name} onChange={(e) => set({ name: e.target.value })} />
        </label>
        {!shared.has(draft.id) && <label className="grow">
          Folder
          <select value={draft.parentId ?? ""} onChange={(e) => set({ parentId: e.target.value || null })}>
            <option value="">Top level</option>
            {folderChoices(nodes, draft.id).map((f) => (
              <option key={f.id} value={f.id}>
                {f.name}
              </option>
            ))}
          </select>
        </label>}
      </div>

      {home && !shared.has(draft.id) && homeOf(nodes, shared, node.parentId) !== home && <p className="muted">Everyone who shares that folder will see this, notes included.</p>}

      {!isSerial && <label>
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
      </label>}

      {draft.kind !== "telnet" && !isSerial && (
        <CredentialFields kind={draft.kind} credential={credential} inherit="Use the folder's credentials" keySource={keySource} onChange={setCredential} onKeySource={setKeySource} />
      )}
      {personal && <p className="muted">On this computer, your own sign-in is used instead.</p>}
      {isManaged && <p className="muted">Uses Windows Remote Management, which has to be on at the other computer. Port 5986 is the one over HTTPS.</p>}
      {api.isDesktop(draft.kind) && (
        <label className="check">
          <input type="checkbox" checked={draft.shareClipboard} onChange={(e) => set({ shareClipboard: e.target.checked })} />
          Share the clipboard with this computer
        </label>
      )}
      {(draft.kind === "rdp" || isFolder) && (
        <>
          <label>
            RD Gateway
            <select
              value={gateway === null ? (draft.parentId ? "inherit" : "none") : gatewayOn ? "own" : "none"}
              onChange={(e) => {
                const choice = e.target.value;
                setGatewayOn(choice === "own");
                set({ gateway: choice === "inherit" ? null : { host: "", credential: api.NO_CREDENTIAL } });
              }}
            >
              {draft.parentId && <option value="inherit">Same as the folder ({folderGateway(nodes, draft.parentId) ?? "none"})</option>}
              <option value="none">None</option>
              <option value="own">Connect through a gateway</option>
            </select>
          </label>
          {gateway && gatewayOn && (
            <>
              <label>
                Gateway address
                <input required spellCheck={false} placeholder="gateway.example.com" value={gateway.host} onChange={(e) => set({ gateway: { ...gateway, host: e.target.value } })} />
              </label>
              <CredentialFields label="Gateway credentials" kind="rdp" credential={gateway.credential} inherit="The same as for the server" keySource="none" onChange={(change) => setDraft((d) => (d.gateway ? { ...d, gateway: { ...d.gateway, credential: { ...d.gateway.credential, ...change } } } : d))} onKeySource={() => {}} />
            </>
          )}
        </>
      )}
      {draft.kind === "rdp" && (
        <label>
          Sound
          <select value={draft.sound} onChange={(e) => set({ sound: e.target.value as api.Node["sound"] })}>
            <option value="here">Play on this computer</option>
            <option value="there">Play on the remote computer</option>
            <option value="off">Don't play</option>
          </select>
        </label>
      )}
      {draft.kind === "rdp" && (
        <label className="check">
          <input type="checkbox" checked={draft.allDisplays} onChange={(e) => set({ allDisplays: e.target.checked })} />
          Open in full screen on all displays
        </label>
      )}
      {draft.kind === "vnc" && (
        <label className="check">
          <input type="checkbox" checked={draft.viewOnly} onChange={(e) => set({ viewOnly: e.target.checked })} />
          View only, without sending keys, mouse or clipboard
        </label>
      )}
      {draft.kind === "ssh" && <Tunnels tunnels={draft.tunnels} onChange={(tunnels) => set({ tunnels })} />}
      {!isFolder && !isWeb && (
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

const SPEEDS = [9600, 19200, 38400, 57600, 115200];

function SerialPort({ name, serial, onName, onChange }: { name: string; serial: api.Serial; onName: (name: string) => void; onChange: (change: Partial<api.Serial>) => void }) {
  const [ports, setPorts] = useState<string[] | null>(null);
  useEffect(() => {
    let current = true;
    api.serialPorts().then((found) => current && setPorts(found), () => {});
    return () => {
      current = false;
    };
  }, []);
  return (
    <>
      <div className="row">
        <label className="grow">
          Serial port
          <input required autoFocus spellCheck={false} list="serial-ports" placeholder={ports?.[0] ?? "COM3"} value={name} onChange={(e) => onName(e.target.value)} />
          <datalist id="serial-ports">{ports?.map((p) => <option key={p} value={p} />)}</datalist>
        </label>
        <label className="speed">
          Speed (baud)
          <input type="number" required min={50} max={4000000} list="serial-speeds" value={serial.baud || ""} onChange={(e) => onChange({ baud: Number(e.target.value) })} />
          <datalist id="serial-speeds">{SPEEDS.map((s) => <option key={s} value={s} />)}</datalist>
        </label>
      </div>
      {ports && <p className="muted">{ports.length ? `Found on this computer: ${ports.join(", ")}.` : "No serial ports found on this computer right now."}</p>}
      <div className="row serial">
        <label>
          Data bits
          <select value={serial.dataBits} onChange={(e) => onChange({ dataBits: Number(e.target.value) })}>
            {[8, 7, 6, 5].map((n) => <option key={n}>{n}</option>)}
          </select>
        </label>
        <label>
          Parity
          <select value={serial.parity} onChange={(e) => onChange({ parity: e.target.value as api.Serial["parity"] })}>
            <option value="none">None</option>
            <option value="odd">Odd</option>
            <option value="even">Even</option>
          </select>
        </label>
        <label>
          Stop bits
          <select value={serial.stopBits} onChange={(e) => onChange({ stopBits: Number(e.target.value) })}>
            {[1, 2].map((n) => <option key={n}>{n}</option>)}
          </select>
        </label>
        <label className="grow">
          Flow control
          <select value={serial.flow} onChange={(e) => onChange({ flow: e.target.value as api.Serial["flow"] })}>
            <option value="none">None</option>
            <option value="xonxoff">XON/XOFF</option>
            <option value="rtscts">RTS/CTS</option>
          </select>
        </label>
      </div>
    </>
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

function AgentKeyChoice({ app, credential, onChange }: { app: api.Manager; credential: api.Credential; onChange: (change: Partial<api.Credential>) => void }) {
  const [keys, setKeys] = useState<api.AgentKey[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [tries, setTries] = useState(0);

  useEffect(() => {
    let current = true;
    setError(null);
    api.agentKeys(app).then(
      (found) => current && setKeys(found),
      (e) => current && setError(String(e)),
    );
    return () => {
      current = false;
    };
  }, [tries, app]);

  const { agentKey, agentKeyName } = credential;
  const missing = agentKey && !keys?.some((k) => k.fingerprint === agentKey);
  return (
    <>
      <label>
        {`Key in ${MANAGERS[app].name}`}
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
      {keys?.length === 0 && <p className="muted">The agent offered no keys. Unlock {MANAGERS[app].name}, then open this again.</p>}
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

/** More than this is quicker to find by typing. */
const MOST_ITEMS = 200;

export function BitwardenPicker({ onPick }: { onPick: (change: Partial<api.Credential>) => void }) {
  const [items, setItems] = useState<api.BitwardenItem[] | null>(null);
  const [locked, setLocked] = useState(false);
  const [password, setPassword] = useState("");
  const [filter, setFilter] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const list = async (unlockWith?: string) => {
    setBusy(true);
    setError(null);
    try {
      if (unlockWith !== undefined) await api.bitwardenUnlock(unlockWith);
      const found = await api.bitwardenItems();
      setItems(found);
      setLocked(!found);
      setPassword("");
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  const shown = (items ?? []).filter((i) => `${i.name} ${i.detail}`.toLowerCase().includes(filter.toLowerCase()));
  return (
    <div className="picker">
      {!items && !locked && (
        <button type="button" disabled={busy} onClick={() => list()}>
          {busy ? "Waiting for Bitwarden…" : "List items"}
        </button>
      )}
      {locked && (
        <div className="row">
          <input
            className="grow"
            type="password"
            autoFocus
            autoComplete="off"
            aria-label="Bitwarden master password"
            placeholder="Master password"
            value={password}
            onChange={(e) => setPassword(e.target.value)}
            onKeyDown={(e) => {
              if (e.key !== "Enter") return;
              // It would save the connection.
              e.preventDefault();
              if (!busy) list(password);
            }}
          />
          <button type="button" disabled={busy} onClick={() => list(password)}>
            {busy ? "Unlocking…" : "Unlock"}
          </button>
        </div>
      )}
      {items && (
        <>
          <input autoFocus aria-label="Filter items" placeholder="Filter items" value={filter} onChange={(e) => setFilter(e.target.value)} />
          <ul>
            {shown.slice(0, MOST_ITEMS).map((i) => (
              <li key={i.id}>
                <button
                  type="button"
                  onClick={() => onPick({ ...(i.username && { username: i.username }), passwordRef: i.password, ...(i.privateKey && { privateKey: i.privateKey }) })}
                >
                  {i.name} <span className="muted">{i.privateKey ? "SSH key" : i.detail}</span>
                </button>
              </li>
            ))}
            {shown.length === 0 && <li className="muted">{items.length ? "No matching items." : "No logins or SSH keys in this vault."}</li>}
            {shown.length > MOST_ITEMS && <li className="muted">Type to find the other {shown.length - MOST_ITEMS}.</li>}
          </ul>
        </>
      )}
      {error && (
        <p className="warning" role="alert">
          {error}
        </p>
      )}
    </div>
  );
}

export function OnePasswordPicker({ onPick }: { onPick: (change: Partial<api.Credential>) => void }) {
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
