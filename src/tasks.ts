import type { Kind, Node, Task } from "./api";

export const hasTerminal = (kind: Kind) => kind === "ssh" || kind === "telnet" || kind === "serial" || kind === "powershell";

/** The tasks for a connection: those for it, for a folder it is in, and for everything. */
export function tasksFor(tasks: Task[], nodes: Node[], node: Node): Task[] {
  const scopes = new Set<string | null>([null, node.id]);
  // A connection from quick connect isn't in the list, and is in no folder.
  for (let at = nodes.find((n) => n.id === node.id)?.parentId; at && !scopes.has(at); at = nodes.find((n) => n.id === at)?.parentId) scopes.add(at);
  return tasks.filter((t) => scopes.has(t.scope)).sort((a, b) => a.name.localeCompare(b.name, undefined, { numeric: true }));
}
