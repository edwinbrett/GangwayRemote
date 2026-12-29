import { useEffect, useState, type ReactNode } from "react";
import type * as api from "./api";
import { KindIcon } from "./KindIcon";
import { shortAddress } from "./quick";
import { ago, clearRecent } from "./recent";

/** Connections to open again, for when there are no tabs. */
export function RecentList({ items, mark, onOpen, onMenu }: {
  items: { node: api.Node; at: number }[];
  mark: (node: api.Node) => ReactNode;
  onOpen: (node: api.Node) => void;
  onMenu: (node: api.Node, x: number, y: number) => void;
}) {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 30_000);
    return () => clearInterval(timer);
  }, []);

  return (
    <section className="recent" aria-labelledby="recent-title">
      <header>
        <h2 id="recent-title">Recent</h2>
        <button title="Empty this list. The connections stay." onClick={clearRecent}>
          Clear
        </button>
      </header>
      <ul>
        {items.map(({ node, at }) => {
          const host = node.kind === "web" ? shortAddress(node.host) : node.host;
          return (
            <li key={node.id}>
              <button
                data-node={node.id}
                title={`Connect to ${node.name}`}
                onClick={() => onOpen(node)}
                onContextMenu={(e) => {
                  e.preventDefault();
                  const box = e.currentTarget.getBoundingClientRect();
                  // The menu key gives no useful position.
                  const mouse = e.button === 2;
                  onMenu(node, mouse ? e.clientX : box.x + 24, mouse ? e.clientY : box.bottom);
                }}
              >
                <KindIcon kind={node.kind} />
                <span className="name">{node.name}</span>
                {host && host !== node.name && <span className="host">{host}</span>}
                {mark(node)}
                <time dateTime={new Date(at).toISOString()}>{ago(at, now)}</time>
              </button>
            </li>
          );
        })}
      </ul>
    </section>
  );
}
