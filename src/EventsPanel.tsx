import { useEffect, useMemo, useRef, useState } from "react";
import type { Manager, WindowsEvent } from "./manage";
import { moveSelection } from "./ManagePanel";

/** How many to read at first. Each "Show more" doubles it. */
const FEWEST = 500;
const MAIN_LOGS = ["Application", "Security", "Setup", "System"];
const LEVELS: Record<number, string> = { 1: "Critical", 2: "Error", 3: "Warning", 5: "Verbose" };
const AUDITS = { failure: "Audit failure", success: "Audit success", "": "" };
const levelOf = (event: WindowsEvent) => AUDITS[event.audit] || LEVELS[event.level] || "Information";
const time = new Intl.DateTimeFormat(undefined, { dateStyle: "short", timeStyle: "medium" });
const timeOf = (event: WindowsEvent) => (event.time ? time.format(event.time) : "");

/** The event logs of a computer. */
export function EventsPanel({ manager, connected }: { manager: Manager; connected: boolean }) {
  const [logs, setLogs] = useState<string[]>([]);
  const [query, setQuery] = useState({ log: "System", show: "", hours: 0, max: FEWEST });
  const [again, setAgain] = useState(0);
  const [events, setEvents] = useState<WindowsEvent[] | null>(null);
  const [more, setMore] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [filter, setFilter] = useState("");
  const [selected, setSelected] = useState("");
  const search = useRef<HTMLInputElement>(null);
  const rows = useRef<HTMLTableSectionElement>(null);

  useEffect(() => {
    manager.focus = () => search.current?.focus({ preventScroll: true });
  }, [manager]);

  // Reading isn't repeated by itself, so that the list holds still while someone reads it.
  useEffect(() => {
    if (!connected) return;
    // An answer to an earlier question must not replace a later one.
    let current = true;
    setBusy(true);
    manager.ask("list", query.log, JSON.stringify(query)).then((answer) => {
      if (!current) return;
      setBusy(false);
      setError(answer.error ?? null);
      setEvents(answer.events ?? []);
      setMore(!!answer.more);
    });
    return () => {
      current = false;
      setBusy(false);
    };
  }, [manager, connected, query, again]);

  useEffect(() => {
    if (connected) manager.ask("logs").then((answer) => answer.logs && setLogs(answer.logs));
  }, [manager, connected]);

  const change = (part: Partial<typeof query>) => {
    // Those of one log mustn't be taken for those of another.
    if (part.log) setEvents(null);
    setSelected("");
    setQuery((old) => ({ ...old, max: FEWEST, ...part }));
  };

  const shown = useMemo(() => {
    const words = filter.toLowerCase().split(/\s+/).filter(Boolean);
    return (events ?? []).filter((event) => {
      const text = `${levelOf(event)} ${timeOf(event)} ${event.source} ${event.event} ${event.message}`.toLowerCase();
      return words.every((word) => text.includes(word));
    });
  }, [events, filter]);
  const current = shown.find((event) => event.id === selected);
  const move = (event: React.KeyboardEvent) => moveSelection(event, shown, selected, setSelected, rows.current);
  const others = logs.filter((log) => !MAIN_LOGS.includes(log)).sort((a, b) => a.localeCompare(b));

  return (
    <div className="manage events">
      <div className="bar">
        <input ref={search} type="search" aria-label="Filter events" placeholder="Filter" value={filter} onChange={(e) => setFilter(e.target.value)} onKeyDown={move} />
        <select className="log" aria-label="Log" value={query.log} onChange={(e) => change({ log: e.target.value })}>
          <optgroup label="Windows">
            {MAIN_LOGS.map((log) => (
              <option key={log}>{log}</option>
            ))}
          </optgroup>
          {others.length > 0 && (
            <optgroup label="Applications and services">
              {others.map((log) => (
                <option key={log}>{log}</option>
              ))}
            </optgroup>
          )}
        </select>
        <select aria-label="Level" value={query.show} onChange={(e) => change({ show: e.target.value })}>
          <option value="">All levels</option>
          <option value="warnings">Warnings and errors</option>
          <option value="errors">Errors only</option>
          <option value="audits">Failed audits</option>
        </select>
        <select aria-label="Period" value={query.hours} onChange={(e) => change({ hours: Number(e.target.value) })}>
          <option value={0}>Any time</option>
          <option value={1}>Last hour</option>
          <option value={24}>Last 24 hours</option>
          <option value={168}>Last 7 days</option>
          <option value={720}>Last 30 days</option>
        </select>
        <button disabled={!connected || busy} onClick={() => setAgain((n) => n + 1)}>
          {busy ? "Reading…" : "Refresh"}
        </button>
      </div>
      {error && (
        <p className="warning" role="alert">
          <span>{error}</span>
        </p>
      )}
      <div className="table" tabIndex={0} onKeyDown={move}>
        <table>
          <thead>
            <tr>
              <th className="level">Level</th>
              <th className="time">Time</th>
              <th className="source">Source</th>
              <th className="number">Event ID</th>
              <th className="wide">Message</th>
            </tr>
          </thead>
          <tbody ref={rows}>
            {shown.map((event) => (
              <tr key={event.id} data-id={event.id} aria-selected={event.id === selected} onClick={() => setSelected(event.id)}>
                <td className="level" data-level={event.audit === "failure" ? 2 : event.level}>
                  {levelOf(event)}
                </td>
                <td className="time">{timeOf(event)}</td>
                <td className="source" title={event.source}>
                  {event.source}
                </td>
                <td className="number">{event.event}</td>
                <td className="wide">{event.message.slice(0, 300)}</td>
              </tr>
            ))}
          </tbody>
        </table>
        {connected && !events && <p className="muted">Reading the log…</p>}
        {events && !error && !shown.length && <p className="muted">{events.length ? "Nothing matches the filter." : "No events."}</p>}
        {events && more && (
          <p className="muted">
            These are the newest {events.length}. The filter only looks through them.{" "}
            <button disabled={!connected || busy} onClick={() => setQuery((old) => ({ ...old, max: old.max * 2 }))}>
              Show more
            </button>
          </p>
        )}
      </div>
      {current && (
        <section className="detail" aria-label="Event">
          <header>
            <strong>
              {levelOf(current)}: {current.source}, event {current.event}
            </strong>
            <span className="muted">{timeOf(current)}</span>
            <button aria-label="Close" onClick={() => setSelected("")}>
              ×
            </button>
          </header>
          <pre>{current.message || "This event has no text."}</pre>
        </section>
      )}
    </div>
  );
}
