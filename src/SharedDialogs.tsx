import { useEffect, useRef, useState } from "react";
import * as api from "./api";
import { BitwardenPicker, CredentialFields, keySourceOf, OnePasswordPicker, withKey } from "./Editor";
import { Dialog } from "./PromptDialog";
import { fieldLabel, fieldValue } from "./shared";

const SHORTEST_PASSWORD = 12;

type Work = () => Promise<api.Library>;

/** Runs something that changes the library, and shows why if it fails. */
function useWork(onDone: (library: api.Library) => void) {
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const run = async (work: Work) => {
    setBusy(true);
    setError(null);
    try {
      onDone(await work());
    } catch (e) {
      setError(String(e));
      setBusy(false);
    }
  };
  const warning = error && (
    <p className="warning" role="alert">
      {error}
    </p>
  );
  return { run, busy, warning, setError };
}

function PathField({ value, saveAs, onChange }: { value: string; /** The name to suggest for a new file. */ saveAs?: string; onChange: (path: string) => void }) {
  return (
    <div className="row path">
      <label className="grow">
        File
        <input required autoFocus spellCheck={false} placeholder={"\\\\server\\share\\team.gangway"} value={value} onChange={(e) => onChange(e.target.value)} />
      </label>
      <button type="button" onClick={async () => onChange((await api.pickShared(saveAs ?? null)) ?? value)}>
        Browse…
      </button>
    </div>
  );
}

function PasswordFields({ password, again, onPassword, onAgain }: { password: string; again: string; onPassword: (value: string) => void; onAgain: (value: string) => void }) {
  return (
    <div className="row">
      <label className="grow">
        Password
        <input required type="password" autoComplete="new-password" minLength={SHORTEST_PASSWORD} value={password} onChange={(e) => onPassword(e.target.value)} />
      </label>
      <label className="grow">
        Password again
        <input required type="password" autoComplete="new-password" value={again} onChange={(e) => onAgain(e.target.value)} />
      </label>
    </div>
  );
}

/** Where this computer finds the password by itself. */
function ReferenceField({ value, onChange }: { value: string; onChange: (reference: string) => void }) {
  const [picking, setPicking] = useState<"" | api.Manager>("");
  const pick = ({ passwordRef }: Partial<api.Credential>) => {
    if (passwordRef) onChange(passwordRef);
    setPicking("");
  };
  return (
    <>
      <label>
        Get the password from
        <select
          value={picking || (value.startsWith("op://") ? "onepassword" : value.startsWith("bw://") ? "bitwarden" : "")}
          onChange={(e) => {
            onChange("");
            setPicking(e.target.value as "" | api.Manager);
          }}
        >
          <option value="">Ask me each time the app starts</option>
          <option value="onepassword">1Password</option>
          <option value="bitwarden">Bitwarden</option>
        </select>
      </label>
      {value && <p className="muted reference">{value}</p>}
      {picking === "onepassword" && <OnePasswordPicker onPick={pick} />}
      {picking === "bitwarden" && <BitwardenPicker onPick={pick} />}
    </>
  );
}

/** Makes a new shared file, from a folder or empty. */
export function ShareDialog({ folder, isNew, onDone, onClose }: { folder: api.Node; isNew: boolean; onDone: (library: api.Library) => void; onClose: () => void }) {
  const [name, setName] = useState(folder.name);
  const [path, setPath] = useState("");
  const [password, setPassword] = useState("");
  const [again, setAgain] = useState("");
  const [reference, setReference] = useState("");
  const { run, busy, warning, setError } = useWork(onDone);
  const submit = () => {
    if (password !== again) return setError("The two passwords aren't the same.");
    run(() => api.sharedCreate(path, password, reference, { ...folder, name: name.trim() || folder.name }));
  };
  return (
    <Dialog title={isNew ? "New shared folder" : `Share "${folder.name}"`} onCancel={onClose} onSubmit={submit}>
      <p>{isNew ? "" : "Moves this folder and everything in it into an encrypted file. "}Everyone who has the file and its password can see and change what is in it.</p>
      {isNew && (
        <label>
          Name
          <input required autoFocus pattern=".*\S.*" title="A name" value={name} onChange={(e) => setName(e.target.value)} />
        </label>
      )}
      <PathField value={path} saveAs={`${name.trim() || "Team"}.gangway`} onChange={setPath} />
      <p className="muted">Put it where your team can reach it: a network folder, or one that OneDrive or SharePoint copies to your computers.</p>
      <PasswordFields password={password} again={again} onPassword={setPassword} onAgain={setAgain} />
      <p className="muted">At least {SHORTEST_PASSWORD} characters. Nobody can open the file without it, so keep it in a password manager.</p>
      <ReferenceField value={reference} onChange={setReference} />
      {warning}
      <footer>
        <button type="button" onClick={onClose}>
          Cancel
        </button>
        <button className="primary" disabled={busy}>
          {busy ? "Sharing…" : "Share"}
        </button>
      </footer>
    </Dialog>
  );
}

/** Adds a file that someone else made. */
export function OpenSharedDialog({ onDone, onClose }: { onDone: (library: api.Library) => void; onClose: () => void }) {
  const [path, setPath] = useState("");
  const [password, setPassword] = useState("");
  const [reference, setReference] = useState("");
  const { run, busy, warning } = useWork(onDone);
  return (
    <Dialog title="Open shared folder" onCancel={onClose} onSubmit={() => run(() => api.sharedOpen(path, password, reference))}>
      <PathField value={path} onChange={setPath} />
      <label>
        Password
        <input required type="password" autoComplete="off" value={password} onChange={(e) => setPassword(e.target.value)} />
      </label>
      <ReferenceField value={reference} onChange={setReference} />
      {warning}
      <footer>
        <button type="button" onClick={onClose}>
          Cancel
        </button>
        <button className="primary" disabled={busy}>
          {busy ? "Opening…" : "Open"}
        </button>
      </footer>
    </Dialog>
  );
}

/** Opens a folder that is in the list, or takes the password that someone else has set. */
export function UnlockDialog({ file, onDone, onClose }: { file: api.SharedFile; onDone: (library: api.Library) => void; onClose: () => void }) {
  const [password, setPassword] = useState("");
  const [master, setMaster] = useState("");
  const [bitwardenLocked, setBitwardenLocked] = useState(false);
  const { run, busy, warning } = useWork(onDone);
  const kept = file.passwordRef !== "";
  const fromManager = () =>
    run(async () => {
      if (master) await api.bitwardenUnlock(master);
      try {
        return await api.sharedUnlock(file.id, null);
      } catch (e) {
        setBitwardenLocked(String(e).includes("Bitwarden is locked"));
        throw e;
      }
    });
  const started = useRef(false);
  useEffect(() => {
    if (kept && !started.current) fromManager();
    started.current = true;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  return (
    <Dialog
      title={file.newPassword ? `New password for "${file.name}"` : `Unlock "${file.name}"`}
      onCancel={onClose}
      onSubmit={() => (password || !kept ? run(() => api.sharedUnlock(file.id, password)) : fromManager())}
    >
      {file.newPassword && <p>Someone has changed the password. Until you enter the new one, you don't get their changes and they don't get yours.</p>}
      {busy && kept && !password ? (
        <p className="muted">Waiting for {file.passwordRef.startsWith("op://") ? "1Password" : "Bitwarden"}…</p>
      ) : (
        <>
          {bitwardenLocked && (
            <label>
              Bitwarden master password
              <input type="password" autoComplete="off" autoFocus value={master} onChange={(e) => setMaster(e.target.value)} />
            </label>
          )}
          <label>
            Password{kept && " of the shared folder, if you want to type it"}
            <input required={!kept} autoFocus={!bitwardenLocked} type="password" autoComplete="off" value={password} onChange={(e) => setPassword(e.target.value)} />
          </label>
        </>
      )}
      {warning}
      <footer>
        <button type="button" onClick={onClose}>
          Cancel
        </button>
        <button className="primary" disabled={busy}>
          {kept && !password ? "Try again" : "Unlock"}
        </button>
      </footer>
    </Dialog>
  );
}

/** Where a shared folder is, how it is doing, and leaving it. */
export function SharedSettingsDialog({ file, onChange, onClose }: { file: api.SharedFile; onChange: (library: api.Library) => void; onClose: () => void }) {
  const [step, setStep] = useState<"settings" | "password" | "remove">("settings");
  const [path, setPath] = useState(file.path);
  const [reference, setReference] = useState(file.passwordRef);
  const [password, setPassword] = useState("");
  const [again, setAgain] = useState("");
  const { run, busy, warning, setError } = useWork((library) => {
    onChange(library);
    onClose();
  });
  const back = () => (setError(null), setStep("settings"));

  if (step === "remove") {
    return (
      <Dialog key="remove" title={`Remove "${file.name}" from this computer?`} onCancel={back} onSubmit={() => run(() => api.sharedRemove(file.id))}>
        <p>The file stays where it is, and others keep using it. You can open it again later.</p>
        {file.unsent && <p className="warning">Changes you made aren't in the file yet, and would be lost.</p>}
        {warning}
        <footer>
          <button type="button" autoFocus onClick={back}>
            Cancel
          </button>
          <button className="danger" disabled={busy}>
            Remove
          </button>
        </footer>
      </Dialog>
    );
  }
  if (step === "password") {
    const submit = () => (password === again ? run(() => api.sharedPassword(file.id, password)) : setError("The two passwords aren't the same."));
    return (
      <Dialog key="password" title={`Change the password of "${file.name}"`} onCancel={back} onSubmit={submit}>
        <p>Everyone else has to enter the new password before they get changes again. Someone who had the old one can still open older copies of the file, and may know what was in it.</p>
        <PasswordFields password={password} again={again} onPassword={setPassword} onAgain={setAgain} />
        {file.passwordRef && <p className="muted">Change it in {file.passwordRef.startsWith("op://") ? "1Password" : "Bitwarden"} too.</p>}
        {warning}
        <footer>
          <button type="button" onClick={back}>
            Cancel
          </button>
          <button className="primary" disabled={busy}>
            Change password
          </button>
        </footer>
      </Dialog>
    );
  }
  return (
    <Dialog key="settings" title={`Shared folder "${file.name}"`} onCancel={onClose} onSubmit={() => run(() => api.sharedSettings(file.id, path, reference))}>
      {file.problem ? <p className="warning">{file.problem}</p> : <p className="muted">{file.locked ? "Locked." : file.unsent ? "Saving your changes…" : "Up to date."}</p>}
      {file.unsent && file.problem && <p>Your changes are kept on this computer, and go into the file as soon as that works again.</p>}
      <PathField value={path} onChange={setPath} />
      <ReferenceField value={reference} onChange={setReference} />
      <div className="row">
        {!file.locked && (
          <button type="button" onClick={() => setStep("password")}>
            Change password…
          </button>
        )}
        <button type="button" onClick={() => setStep("remove")}>
          Remove from this computer…
        </button>
      </div>
      {warning}
      <footer>
        <button type="button" onClick={onClose}>
          Cancel
        </button>
        <button className="primary" disabled={busy}>
          Save
        </button>
      </footer>
    </Dialog>
  );
}

/** How this computer signs in, whatever the shared folder says. */
export function PersonalDialog({ node, own, isRoot, onDone, onClose }: { node: api.Node; own: api.Credential | undefined; isRoot: boolean; onDone: (library: api.Library) => void; onClose: () => void }) {
  const [credential, setCredential] = useState(own ?? api.newNode(node.kind, null).credential);
  const [keySource, setKeySource] = useState(() => keySourceOf(credential));
  const { run, busy, warning } = useWork(onDone);
  const folder = node.kind === "folder";
  return (
    <Dialog title={`My sign-in for "${node.name}"`} onCancel={onClose} onSubmit={() => run(() => api.sharedPersonal(node.id, credential.mode === "inherit" ? null : withKey(credential, keySource)))}>
      <p>
        Only for you, on this computer. It isn't saved in the shared file.
        {folder && " It is used for everything in this folder that has no credentials of its own."}
      </p>
      <CredentialFields kind={node.kind} credential={credential} inherit={isRoot ? "As the shared folder says" : "As the shared folder says, or my sign-in for the folder above"} keySource={keySource} onChange={(change) => setCredential((c) => ({ ...c, ...change }))} onKeySource={setKeySource} />
      {warning}
      <footer>
        <button type="button" onClick={onClose}>
          Cancel
        </button>
        <button className="primary" disabled={busy}>
          Save
        </button>
      </footer>
    </Dialog>
  );
}

const when = (at: number) => new Date(at).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" });

/** What someone else changed at the same time. Theirs is in place, and yours can still replace it. */
export function ClashDialog({ files, nodes, onChange, onClose }: { files: api.SharedFile[]; nodes: api.Node[]; onChange: (library: api.Library) => void; onClose: () => void }) {
  const clashes = files.flatMap((file) => file.clashes.map((clash) => ({ file, clash })));
  const [error, setError] = useState<string | null>(null);
  const choose = (file: api.SharedFile, clash: api.Clash, mine: boolean) =>
    api.sharedResolve(file.id, clash.key, mine).then(
      (library) => {
        setError(null);
        onChange(library);
      },
      (e) => setError(String(e)),
    );
  useEffect(() => {
    if (!clashes.length) onClose();
  }, [clashes.length, onClose]);
  return (
    <Dialog title="Changed by two people" onCancel={onClose} onSubmit={onClose}>
      <p>You and someone else changed the same thing. Theirs is in use now. Choose which to keep.</p>
      <ul className="clashes">
        {clashes.map(({ file, clash }) => (
          <li key={clash.key}>
            <strong>{String(clash.theirs.name)}</strong> <span className="muted">in {file.name}{clash.change && `, changed by ${clash.change.by} on ${when(clash.change.at)}`}</span>
            <dl>
              {clash.fields.map((field) => (
                <div key={field}>
                  <dt>{fieldLabel(field)}</dt>
                  <dd>
                    <span className="muted">Yours</span> {fieldValue(field, clash.mine[field], nodes)}
                  </dd>
                  <dd>
                    <span className="muted">Theirs</span> {fieldValue(field, clash.theirs[field], nodes)}
                  </dd>
                </div>
              ))}
            </dl>
            <div className="row">
              <button type="button" onClick={() => choose(file, clash, true)}>
                Use mine
              </button>
              <button type="button" onClick={() => choose(file, clash, false)}>
                Keep theirs
              </button>
            </div>
          </li>
        ))}
      </ul>
      {error && (
        <p className="warning" role="alert">
          {error}
        </p>
      )}
      <footer>
        <button className="primary">Decide later</button>
      </footer>
    </Dialog>
  );
}
