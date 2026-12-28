import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import type { Kind } from "./api";
import { actionsFor, formatMemory, formatUptime, START_MODES, startMode, type Action, type Item, type Machine, type Manager, type Service } from "./manage";
import { Menu } from "./Menu";
import { Dialog } from "./PromptDialog";

const EVERY = 10000;

interface Column {
  label: string;
  className: string;
  text: (item: Item) => string;
}
const SERVICES: Column[] = [
  { label: "Service", className: "wide", text: (i) => i.name },
  { label: "State", className: "state", text: (i) => i.state },
  { label: "Start type", className: "mode", text: (i) => START_MODES[startMode(i as Service)] ?? (i as Service).mode },
  { label: "Runs as", className: "account", text: (i) => (i as Service).account },
];
const running = (value: string) => (i: Item) => (i.state === "Off" || i.state === "Saved" ? "" : value);
const MACHINES: Column[] = [
  { label: "Machine", className: "wide", text: (i) => i.name },
  { label: "State", className: "state", text: (i) => i.state },
  { label: "CPU", className: "number", text: (i) => running(`${(i as Machine).cpu}%`)(i) },
  { label: "Memory", className: "number", text: (i) => running(formatMemory((i as Machine).memory))(i) },
  { label: "Up for", className: "uptime", text: (i) => formatUptime((i as Machine).uptime) },
  { label: "Addresses", className: "account", text: (i) => (i as Machine).addresses.join(", ") },
];

/** Up and down in a list whose rows have the item's id. */
export function moveSelection(event: React.KeyboardEvent, shown: { id: string }[], selected: string, select: (id: string) => void, rows: HTMLElement | null) {
  const step = { ArrowDown: 1, ArrowUp: -1 }[event.key];
  if (!step || !shown.length) return;
  event.preventDefault();
  const at = shown.findIndex((item) => item.id === selected);
  const next = shown[at < 0 ? 0 : Math.min(shown.length - 1, Math.max(0, at + step))];
  select(next.id);
  rows?.querySelector(`[data-id="${CSS.escape(next.id)}"]`)?.scrollIntoView({ block: "nearest" });
}

/** The services or virtual machines of a computer. */
export function ManagePanel({ kind, manager, connected, visible }: { kind: Kind; manager: Manager; connected: boolean; visible: boolean }) {
  useSyncExternalStore(manager.subscribe, manager.version);
  const [filter, setFilter] = useState("");
  const [selected, setSelected] = useState("");
  const [busy, setBusy] = useState<Record<string, string>>({});
  const [problem, setProblem] = useState<string | null>(null);
  const [asking, setAsking] = useState<{ action: Action; item: Item; dependents: string[] } | null>(null);
  const [menu, setMenu] = useState<{ x: number; y: number } | null>(null);
  const search = useRef<HTMLInputElement>(null);
  const rows = useRef<HTMLTableSectionElement>(null);
  const isServices = kind === "services";
  const columns = isServices ? SERVICES : MACHINES;

  useEffect(() => {
    manager.focus = () => search.current?.focus({ preventScroll: true });
  }, [manager]);

  useEffect(() => {
    if (!connected || !visible) return;
    let timer = 0;
    let stopped = false;
    const next = async () => {
      if (!document.hidden) await manager.refresh();
      if (!stopped) timer = window.setTimeout(next, EVERY);
    };
    next();
    return () => {
      stopped = true;
      window.clearTimeout(timer);
    };
  }, [manager, connected, visible]);

  const words = filter.toLowerCase().split(/\s+/).filter(Boolean);
  const shown = (manager.items ?? []).filter((item) => {
    const text = `${isServices ? item.id : ""} ${columns.map((c) => c.text(item)).join(" ")}`.toLowerCase();
    return words.every((word) => text.includes(word));
  });
  const current = shown.find((item) => item.id === selected);
  const actions = current ? actionsFor(kind, current) : [];
  const idle = connected && !!current && !busy[current.id];

  const act = async (item: Item, label: string, action: string, value = "") => {
    setProblem(null);
    setBusy((old) => ({ ...old, [item.id]: `${label}…` }));
    const { error } = await manager.ask(action, item.id, value);
    setBusy(({ [item.id]: _, ...rest }) => rest);
    if (error) setProblem(`${label} "${item.name}": ${error}`);
  };
  const request = async (item: Item, action: Action) => {
    if (!action.warning) return act(item, action.label, action.id);
    let dependents: string[] = [];
    if (isServices) {
      const answer = await manager.ask("dependents", item.id);
      if (answer.error) return setProblem(`${action.label} "${item.name}": ${answer.error}`);
      dependents = answer.dependents ?? [];
    }
    setAsking({ action, item, dependents });
  };

  const move = (event: React.KeyboardEvent) => moveSelection(event, shown, selected, setSelected, rows.current);

  const error = problem ?? manager.error;
  const buttons = (inMenu: boolean) => (
    <>
      {!isServices && (
        <button role={inMenu ? "menuitem" : undefined} disabled={!idle} title="Show its screen in Windows' own viewer" onClick={() => act(current!, "Console", "console", current!.name)}>
          Console
        </button>
      )}
      {actions.map((action) => (
        <button key={action.id} role={inMenu ? "menuitem" : undefined} disabled={!idle} onClick={() => request(current!, action)}>
          {action.label}
        </button>
      ))}
    </>
  );

  return (
    <div className="manage">
      <div className="bar">
        <input ref={search} type="search" aria-label={isServices ? "Filter services" : "Filter machines"} placeholder="Filter" value={filter} onChange={(e) => setFilter(e.target.value)} onKeyDown={move} />
        {current && buttons(false)}
        {current && isServices && (
          <select aria-label="Start type" disabled={!idle} value={startMode(current as Service)} onChange={(e) => act(current, "Change start type of", "mode", e.target.value)}>
            {!startMode(current as Service) && <option value="">{(current as Service).mode}</option>}
            {Object.entries(START_MODES).map(([id, label]) => (
              <option key={id} value={id}>
                {label}
              </option>
            ))}
          </select>
        )}
      </div>
      {error && (
        <p className="warning" role="alert">
          <span>{error}</span>
          <button onClick={() => (problem ? setProblem(null) : manager.refresh())}>{problem ? "Dismiss" : "Try again"}</button>
        </p>
      )}
      <div className="table" tabIndex={0} onKeyDown={move}>
        <table>
          <thead>
            <tr>
              {columns.map((c) => (
                <th key={c.label} className={c.className}>
                  {c.label}
                </th>
              ))}
            </tr>
          </thead>
          <tbody ref={rows}>
            {shown.map((item) => (
              <tr
                key={item.id}
                data-id={item.id}
                aria-selected={item.id === selected}
                title={isServices ? (item as Service).about : undefined}
                onClick={() => setSelected(item.id)}
                onContextMenu={(e) => {
                  e.preventDefault();
                  setSelected(item.id);
                  setMenu({ x: e.clientX, y: e.clientY });
                }}
              >
                {columns.map((c, at) => (
                  <td key={c.label} className={c.className} data-state={at === 1 ? item.state : undefined}>
                    {at === 1 && busy[item.id] ? busy[item.id] : c.text(item)}
                  </td>
                ))}
              </tr>
            ))}
          </tbody>
        </table>
        {connected && !manager.items && !error && <p className="muted">Reading the list…</p>}
        {manager.items && !shown.length && <p className="muted">{manager.items.length ? "Nothing matches the filter." : isServices ? "No services." : "There are no virtual machines on this computer."}</p>}
      </div>
      {menu && current && (isServices ? actions.length > 0 : true) && (
        <Menu x={menu.x} y={menu.y} onClose={() => setMenu(null)}>
          {buttons(true)}
        </Menu>
      )}
      {asking && (
        <Dialog
          title={`${asking.action.label} "${asking.item.name}"?`}
          onCancel={() => setAsking(null)}
          onSubmit={() => {
            setAsking(null);
            act(asking.item, asking.action.label, asking.action.id);
          }}
        >
          <p>{asking.action.warning}</p>
          {asking.dependents.length > 0 && (
            <div>
              <p>{asking.action.id === "restart" ? "These services need it, and restart too:" : "These services need it, and stop too:"}</p>
              <ul className="found">
                {asking.dependents.map((name) => (
                  <li key={name}>{name}</li>
                ))}
              </ul>
            </div>
          )}
          <footer>
            <button type="button" autoFocus onClick={() => setAsking(null)}>
              Cancel
            </button>
            <button className="danger">{asking.action.label}</button>
          </footer>
        </Dialog>
      )}
    </div>
  );
}
