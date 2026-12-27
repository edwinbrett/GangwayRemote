import { getCurrentWindow } from "@tauri-apps/api/window";
import { useEffect, useImperativeHandle, useLayoutEffect, useRef, useState, type ReactNode, type Ref } from "react";
import * as api from "./api";
import * as layouts from "./layout";
import { Menu } from "./Menu";
import { Dialog } from "./PromptDialog";
import { SessionView, type Handle } from "./SessionView";
import { hasTerminal, tasksFor } from "./tasks";

const STRIP = 36;
/** How far a pressed tab moves before it counts as a drag. */
const DRAG_START = 6;

interface Tab {
  id: string;
  node: api.Node;
  state: api.Status["state"];
  resume?: api.Resume;
  files?: api.FilesView;
  /** To run once it is connected. */
  command?: string;
  /** Changes when the view has to start over with the same tab. */
  version: number;
}

interface State {
  tabs: Tab[];
  layout: layouts.Layout;
  /** The pane being used. New sessions open there. */
  focused: string;
}

type Target =
  | { kind: "strip"; pane: string; index: number; mark: layouts.Rect }
  | { kind: "pane"; pane: string; side: layouts.Side | null; mark: layouts.Rect }
  | { kind: "outside" };

interface Drag {
  tab: Tab;
  x: number;
  y: number;
  target: Target | null;
}

export interface WorkspaceHandle {
  open: (node: api.Node) => void;
  /** Opens a connection and runs a task on it. */
  openAndRun: (node: api.Node, task: api.Task) => void;
}

const NO_FILES: api.FilesView = { open: false, path: "" };

const box = ({ x, y, width, height }: layouts.Rect) => ({ left: x, top: y, width, height });

/**
 * The tabs of one window, in one or more panes. Sessions are drawn over the panes rather than
 * inside them, so moving a tab between panes never restarts its view.
 */
export function Workspace({ ref, detached = false, canSave, onSave, onTasks, children }: {
  ref?: Ref<WorkspaceHandle>;
  /** This window exists only for its tabs, and closes with the last one. */
  detached?: boolean;
  /** For connections from quick connect. */
  canSave?: (node: api.Node) => boolean;
  onSave?: (node: api.Node) => void;
  /** Opens the list of tasks to change it. */
  onTasks?: () => void;
  /** Shown when there are no tabs. */
  children?: ReactNode;
}) {
  const [state, setState] = useState<State>(() => {
    const pane = layouts.newPane();
    return { tabs: [], layout: pane, focused: pane.id };
  });
  const [area, setArea] = useState({ width: 0, height: 0 });
  const [drag, setDrag] = useState<Drag | null>(null);
  const [menu, setMenu] = useState<{ tab: string; x: number; y: number } | null>(null);
  const [taskMenu, setTaskMenu] = useState<{ tab: string; x: number; y: number; opener: HTMLElement | null; tasks: api.Task[] } | null>(null);
  const [asking, setAsking] = useState<{ task: api.Task; on: string; run: () => void } | null>(null);
  const [error, setError] = useState<{ title: string; text: string } | null>(null);
  const [closing, setClosing] = useState(0);
  const element = useRef<HTMLDivElement>(null);
  const handles = useRef(new Map<string, Handle>());
  const moving = useRef(new Set<string>());
  const latest = useRef(state);
  latest.current = state;

  /** Keeps the focus on a pane that exists. */
  const change = (work: (old: State) => State) =>
    setState((old) => {
      const next = work(old);
      const all = layouts.panes(next.layout);
      return all.some((p) => p.id === next.focused) ? next : { ...next, focused: all[0].id };
    });
  const arrange = (work: (layout: layouts.Layout) => layouts.Layout, tab: string) =>
    change((old) => {
      const layout = work(old.layout);
      return { ...old, layout, focused: layouts.paneOf(layout, tab)?.id ?? old.focused };
    });

  const add = (tab: Tab) =>
    change((old) => ({ ...old, tabs: [...old.tabs, tab], layout: layouts.placeTab(old.layout, old.focused, tab.id) }));
  const remove = (id: string) =>
    change((old) => ({ ...old, tabs: old.tabs.filter((t) => t.id !== id), layout: layouts.removeTab(old.layout, id) }));
  const select = (id: string) => {
    arrange((layout) => layouts.activate(layout, id), id);
    // Showing it focuses it, but it may be showing already.
    setTimeout(() => handles.current.get(id)?.focus());
  };

  const open = (node: api.Node, command?: string) => add({ id: crypto.randomUUID(), node, command, state: "connecting", version: 0 });
  const askFirst = (task: api.Task, node: api.Node, run: () => void) => (task.confirm ? setAsking({ task, on: node.name || node.host, run }) : run());
  useImperativeHandle(ref, () => ({
    open: (node) => open(node),
    openAndRun: (node, task) => askFirst(task, node, () => open(node, task.command)),
  }));

  const showTasks = async (tab: Tab, x: number, y: number, opener: HTMLElement | null = null) => {
    try {
      const { tasks, nodes } = await api.currentDocument();
      setTaskMenu({ tab: tab.id, x, y, opener, tasks: tasksFor(tasks, nodes, tab.node) });
    } catch (e) {
      setError({ title: "Tasks not available", text: String(e) });
    }
  };
  const runTask = (id: string, task: api.Task) => {
    const tab = latest.current.tabs.find((t) => t.id === id);
    if (!tab) return;
    askFirst(task, tab.node, () => {
      select(id);
      handles.current.get(id)?.run(task.command);
    });
  };

  const setFiles = (id: string, set: (old: api.FilesView) => api.FilesView) =>
    change((old) => ({ ...old, tabs: old.tabs.map((t) => (t.id === id ? { ...t, files: set(t.files ?? NO_FILES) } : t)) }));
  const toggleFiles = (id: string) => setFiles(id, (old) => ({ ...old, open: !old.open }));

  /** Moves a tab, with its session still running, to another window. */
  const send = async (id: string, to: string | null, atCursor = false) => {
    const tab = latest.current.tabs.find((t) => t.id === id);
    const handle = handles.current.get(id);
    if (!tab || !handle || moving.current.has(id)) return;
    moving.current.add(id);
    const resume = await handle.release();
    try {
      const files = latest.current.tabs.find((t) => t.id === id)?.files;
      await api.handOff({ node: tab.node, resume, files }, to, atCursor);
      remove(id);
    } catch (e) {
      setError({ title: "Tab not moved", text: `The tab couldn't be moved: ${e}` });
      // Pick the session up again here.
      change((old) => ({ ...old, tabs: old.tabs.map((t) => (t.id === id ? { ...t, resume, version: t.version + 1 } : t)) }));
    } finally {
      moving.current.delete(id);
    }
  };

  // Tabs coming from other windows.
  const adopted = useRef(false);
  useEffect(() => {
    const adopt = async () => {
      for (const { node, resume, files } of await api.takeHandoffs()) {
        add({ id: crypto.randomUUID(), node, resume, files, state: resume.status.state, version: 0 });
        adopted.current = true;
      }
    };
    const current = getCurrentWindow();
    const unlisten = current.listen("handoff", adopt);
    adopt();
    const uncloser = current.onCloseRequested(async (event) => {
      if (detached) {
        // Closing the window isn't a request to disconnect.
        const live = latest.current.tabs.filter((t) => t.state !== "closed");
        for (const tab of live) await send(tab.id, "main");
      } else {
        const others = await api.otherWindows();
        if (others) {
          event.preventDefault();
          setClosing(others);
        }
      }
    });
    return () => {
      unlisten.then((stop) => stop());
      uncloser.then((stop) => stop());
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    if (detached && adopted.current && state.tabs.length === 0) getCurrentWindow().destroy();
  }, [detached, state.tabs.length]);

  const focusedPane = layouts.panes(state.layout).find((p) => p.id === state.focused);
  const title = state.tabs.find((t) => t.id === focusedPane?.active)?.node.name;
  useEffect(() => {
    if (detached && title) getCurrentWindow().setTitle(title);
  }, [detached, title]);

  useLayoutEffect(() => {
    const measureArea = () => {
      const { width, height } = element.current!.getBoundingClientRect();
      setArea({ width: Math.floor(width), height: Math.floor(height) });
    };
    // Now as well, so that no session starts out at size zero.
    measureArea();
    const observer = new ResizeObserver(measureArea);
    observer.observe(element.current!);
    return () => observer.disconnect();
  }, []);

  const measured = layouts.measure(state.layout, { x: 0, y: 0, ...area });
  const body = (rect: layouts.Rect): layouts.Rect => ({ ...rect, y: rect.y + STRIP, height: Math.max(0, rect.height - STRIP) });

  /** What a drop at this point of the window would do. */
  const targetAt = (clientX: number, clientY: number, tab: string): Target | null => {
    if (clientX < 0 || clientY < 0 || clientX >= window.innerWidth || clientY >= window.innerHeight) return { kind: "outside" };
    const origin = element.current!.getBoundingClientRect();
    const [x, y] = [clientX - origin.x, clientY - origin.y];
    const hit = measured.panes.find(({ rect: r }) => x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height);
    if (!hit) return null;
    const { pane, rect } = hit;
    if (y < rect.y + STRIP) {
      const boxes = pane.tabs.map((id) => document.getElementById(`tab-${id}`)!.getBoundingClientRect());
      const after = boxes.findIndex((b) => clientX < b.x + b.width / 2);
      const index = after < 0 ? boxes.length : after;
      const edge = index < boxes.length ? boxes[index].x : boxes[boxes.length - 1].right;
      const mark = { x: Math.min(Math.max(edge - origin.x - 1, rect.x), rect.x + rect.width - 3), y: rect.y, width: 3, height: STRIP };
      return { kind: "strip", pane: pane.id, index, mark };
    }
    const only = pane.tabs.length === 1 && pane.tabs[0] === tab;
    const side = only ? null : layouts.dropSide(x, y, body(rect));
    return { kind: "pane", pane: pane.id, side, mark: layouts.half(body(rect), side) };
  };

  const drop = async (tab: string, target: Target) => {
    if (target.kind === "strip") return arrange((l) => layouts.placeTab(l, target.pane, tab, target.index), tab);
    if (target.kind === "pane") {
      const { pane, side } = target;
      if (side) return arrange((l) => layouts.splitPane(l, pane, side, tab), tab);
      if (layouts.paneOf(state.layout, tab)?.id === pane) return;
      return arrange((l) => layouts.placeTab(l, pane, tab), tab);
    }
    const under = await api.windowUnderCursor();
    // The only tab of a detached window already has a window of its own.
    if (under || !detached || latest.current.tabs.length > 1) await send(tab, under, true);
  };

  const press = (event: React.PointerEvent<HTMLElement>, tab: Tab) => {
    if (event.button !== 0) return;
    const source = event.currentTarget;
    const { pointerId, clientX, clientY } = event;
    let current: Drag | null = null;
    const show = (next: Drag | null) => setDrag((current = next));
    const move = (e: PointerEvent) => {
      if (!current && Math.hypot(e.clientX - clientX, e.clientY - clientY) < DRAG_START) return;
      // Keeps the moves coming when the pointer leaves the window.
      if (!current) source.setPointerCapture(pointerId);
      show({ tab, x: e.clientX, y: e.clientY, target: targetAt(e.clientX, e.clientY, tab.id) });
    };
    const stop = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", stop);
      window.removeEventListener("keydown", escape, true);
      show(null);
    };
    const up = () => {
      const done = current;
      stop();
      if (done?.target) drop(tab.id, done.target);
    };
    const escape = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || !current) return;
      e.preventDefault();
      e.stopPropagation();
      stop();
    };
    // On the window, because a quick flick leaves the tab before the drag has started.
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", stop);
    window.addEventListener("keydown", escape, true);
  };

  const divide = (event: React.PointerEvent<HTMLElement>, { split, area: whole }: layouts.Measured["dividers"][number]) => {
    event.preventDefault();
    const bar = event.currentTarget;
    bar.setPointerCapture(event.pointerId);
    const origin = element.current!.getBoundingClientRect();
    const move = (e: PointerEvent) => {
      const ratio =
        split.direction === "row"
          ? (e.clientX - origin.x - whole.x - layouts.GAP / 2) / (whole.width - layouts.GAP)
          : (e.clientY - origin.y - whole.y - layouts.GAP / 2) / (whole.height - layouts.GAP);
      change((old) => ({ ...old, layout: layouts.setRatio(old.layout, split.id, ratio) }));
    };
    bar.addEventListener("pointermove", move);
    bar.addEventListener("lostpointercapture", () => bar.removeEventListener("pointermove", move), { once: true });
  };
  const nudge = (event: React.KeyboardEvent, split: layouts.Split) => {
    const keys = split.direction === "row" ? ["ArrowLeft", "ArrowRight"] : ["ArrowUp", "ArrowDown"];
    const step = [-0.03, 0.03][keys.indexOf(event.key)];
    if (!step) return;
    event.preventDefault();
    change((old) => ({ ...old, layout: layouts.setRatio(old.layout, split.id, split.ratio + step) }));
  };

  const menuNode = menu && state.tabs.find((t) => t.id === menu.tab)?.node;
  const menuPane = menu && layouts.paneOf(state.layout, menu.tab);
  const place = new Map(measured.panes.map(({ pane, rect }) => [pane.id, rect]));

  return (
    <div className="workspace" ref={element}>
      {state.tabs.length > 0 &&
        measured.panes.map(({ pane, rect }) => {
          const front = state.tabs.find((t) => t.id === pane.active);
          return (
          <div
            key={pane.id}
            className="tabs"
            role="tablist"
            aria-label="Sessions"
            data-focused={pane.id === state.focused}
            style={box({ ...rect, height: STRIP })}
            onWheel={(e) => (e.currentTarget.scrollLeft += e.deltaY)}
          >
            {pane.tabs.map((id) => {
              const tab = state.tabs.find((t) => t.id === id)!;
              const active = id === pane.active;
              return (
                <div
                  key={id}
                  id={`tab-${id}`}
                  className={`tab ${tab.state}`}
                  data-active={active}
                  data-dragging={drag?.tab.id === id}
                  onContextMenu={(e) => {
                    e.preventDefault();
                    const at = e.currentTarget.getBoundingClientRect();
                    // The menu key gives no useful position.
                    setMenu({ tab: id, x: e.clientX || at.x, y: e.clientY || at.bottom });
                  }}
                >
                  <button role="tab" aria-selected={active} onPointerDown={(e) => press(e, tab)} onClick={() => select(id)} onAuxClick={(e) => e.button === 1 && remove(id)}>
                    <span className="dot" aria-label={tab.state} />
                    {tab.node.name}
                  </button>
                  <button className="close" aria-label={`Close ${tab.node.name}`} onClick={() => remove(id)}>
                    ×
                  </button>
                </div>
              );
            })}
            {front && hasTerminal(front.node.kind) && (
              <div className="tools">
                <button
                  className="show-tasks"
                  aria-haspopup="menu"
                  aria-expanded={taskMenu?.tab === front.id}
                  title="Run saved commands"
                  onClick={(e) => {
                    if (taskMenu?.tab === front.id) return setTaskMenu(null);
                    const at = e.currentTarget.getBoundingClientRect();
                    showTasks(front, at.x, at.bottom + 4, e.currentTarget);
                  }}
                >
                  Tasks
                </button>
                {front.node.kind === "ssh" && (
                  <button className="show-files" aria-pressed={!!front.files?.open} title="Files on this server" onClick={() => toggleFiles(front.id)}>
                    Files
                  </button>
                )}
              </div>
            )}
          </div>
          );
        })}
      {state.tabs.map((tab) => {
        const pane = layouts.paneOf(state.layout, tab.id)!;
        const visible = pane.active === tab.id;
        return (
          <SessionView
            key={`${tab.id} ${tab.version}`}
            node={tab.node}
            resume={tab.resume}
            command={tab.command}
            visible={visible}
            focused={visible && pane.id === state.focused}
            style={box(body(place.get(pane.id)!))}
            files={tab.files ?? NO_FILES}
            onFiles={(files) => setFiles(tab.id, () => files)}
            onFocus={() => change((old) => ({ ...old, focused: layouts.paneOf(old.layout, tab.id)?.id ?? old.focused }))}
            onHandle={(handle) => (handle ? handles.current.set(tab.id, handle) : handles.current.delete(tab.id))}
            onState={(next) => change((old) => ({ ...old, tabs: old.tabs.map((t) => (t.id === tab.id ? { ...t, state: next } : t)) }))}
          />
        );
      })}
      {measured.dividers.map((divider) => (
        <div
          key={divider.split.id}
          className={`divider ${divider.split.direction}`}
          role="separator"
          aria-label="Resize panes"
          aria-orientation={divider.split.direction === "row" ? "vertical" : "horizontal"}
          aria-valuenow={Math.round(divider.split.ratio * 100)}
          tabIndex={0}
          style={box(divider.rect)}
          onPointerDown={(e) => divide(e, divider)}
          onKeyDown={(e) => nudge(e, divider.split)}
          onDoubleClick={() => change((old) => ({ ...old, layout: layouts.setRatio(old.layout, divider.split.id, 0.5) }))}
        />
      ))}
      {state.tabs.length === 0 && children && <div className="empty">{children}</div>}
      {drag?.target && drag.target.kind !== "outside" && (
        <div className={`drop ${drag.target.kind === "strip" ? "mark" : ""}`} style={box(drag.target.mark)} />
      )}
      {drag && (
        <div className="held" style={{ left: drag.x + 12, top: drag.y + 10 }}>
          {drag.tab.node.name}
        </div>
      )}
      {menu && menuPane && (
        <Menu x={menu.x} y={menu.y} onClose={() => setMenu(null)}>
          {menuNode && canSave?.(menuNode) && (
            <button role="menuitem" onClick={() => onSave!(menuNode)}>
              Save connection
            </button>
          )}
          {menuNode?.kind === "ssh" && (
            <button role="menuitem" onClick={() => toggleFiles(menu.tab)}>
              {state.tabs.find((t) => t.id === menu.tab)?.files?.open ? "Hide files" : "Show files"}
            </button>
          )}
          {menuNode && hasTerminal(menuNode.kind) && (
            <button role="menuitem" onClick={() => showTasks(state.tabs.find((t) => t.id === menu.tab)!, menu.x, menu.y)}>
              Run task…
            </button>
          )}
          <button role="menuitem" disabled={menuPane.tabs.length < 2} onClick={() => arrange((l) => layouts.splitPane(l, menuPane.id, "right", menu.tab), menu.tab)}>
            Split right
          </button>
          <button role="menuitem" disabled={menuPane.tabs.length < 2} onClick={() => arrange((l) => layouts.splitPane(l, menuPane.id, "bottom", menu.tab), menu.tab)}>
            Split down
          </button>
          <button role="menuitem" disabled={detached && state.tabs.length < 2} onClick={() => send(menu.tab, null)}>
            Move to new window
          </button>
          {detached && (
            <button role="menuitem" onClick={() => send(menu.tab, "main")}>
              Move to main window
            </button>
          )}
          <button role="menuitem" onClick={() => remove(menu.tab)}>
            Close
          </button>
        </Menu>
      )}
      {taskMenu && (
        <Menu key={taskMenu.tab} x={taskMenu.x} y={taskMenu.y} opener={taskMenu.opener} onClose={() => setTaskMenu(null)}>
          {taskMenu.tasks.map((task) => (
            <button key={task.id} role="menuitem" title={task.command} disabled={state.tabs.find((t) => t.id === taskMenu.tab)?.state !== "connected"} onClick={() => runTask(taskMenu.tab, task)}>
              {task.name}
            </button>
          ))}
          {taskMenu.tasks.length === 0 && <p className="muted">No tasks for this connection</p>}
          {onTasks && (
            <button role="menuitem" className="after" onClick={onTasks}>
              Manage tasks
            </button>
          )}
        </Menu>
      )}
      {asking && (
        <Dialog
          title={`Run "${asking.task.name}" on ${asking.on}?`}
          onCancel={() => setAsking(null)}
          onSubmit={() => {
            setAsking(null);
            asking.run();
          }}
        >
          <pre className="code">{asking.task.command}</pre>
          <footer>
            <button type="button" autoFocus onClick={() => setAsking(null)}>
              Cancel
            </button>
            <button className="primary">Run</button>
          </footer>
        </Dialog>
      )}
      {error && (
        <Dialog title={error.title} onCancel={() => setError(null)} onSubmit={() => setError(null)}>
          <p>{error.text}</p>
          <footer>
            <button className="primary">OK</button>
          </footer>
        </Dialog>
      )}
      {closing > 0 && (
        <Dialog title="Close Gangway Remote?" onCancel={() => setClosing(0)} onSubmit={() => getCurrentWindow().destroy()}>
          <p>{closing === 1 ? "The other window closes too, and its sessions end." : `The ${closing} other windows close too, and their sessions end.`}</p>
          <footer>
            <button type="button" autoFocus onClick={() => setClosing(0)}>
              Cancel
            </button>
            <button className="danger">Close all</button>
          </footer>
        </Dialog>
      )}
    </div>
  );
}
