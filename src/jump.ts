import type { Node } from "./api";

type Place = Pick<Node, "id" | "parentId" | "jump"> & Partial<Pick<Node, "kind">>;

/** The jump host set by the nearest folder that has one, or null. As `Document::jump` in model.rs. */
export function folderJump(nodes: Node[], { id, parentId }: Place): Node | null {
  const seen = new Set<string>();
  for (let at = parentId; at && !seen.has(at); ) {
    seen.add(at);
    const folder = nodes.find((n) => n.id === at);
    if (!folder) break;
    // The jump host of a folder can be in that folder.
    if (folder.jump !== null) return folder.jump === id ? null : (nodes.find((n) => n.id === folder.jump) ?? null);
    at = folder.parentId;
  }
  return null;
}

/** The address of the gateway set by the nearest folder that says, or null. As `Document::gateway` in model.rs. */
export function folderGateway(nodes: Node[], parentId: string | null): string | null {
  const seen = new Set<string>();
  for (let at = parentId; at && !seen.has(at); ) {
    seen.add(at);
    const folder = nodes.find((n) => n.id === at);
    if (folder?.gateway) return folder.gateway.host.trim() || null;
    at = folder?.parentId ?? null;
  }
  return null;
}

/** What a connection goes through first on the way back from its server, or null if it is direct. */
export const jumpOf = (nodes: Node[], node: Place): Node | null =>
  node.kind === "serial" ? null : node.jump === null ? folderJump(nodes, node) : (nodes.find((n) => n.id === node.jump) ?? null);
