/** How panes divide a window. Pure functions: every change returns a new layout. */

export interface Pane {
  type: "pane";
  id: string;
  tabs: string[];
  active: string | null;
}

export interface Split {
  type: "split";
  id: string;
  /** "row" puts the halves side by side. */
  direction: "row" | "column";
  /** The first half's share. */
  ratio: number;
  first: Layout;
  second: Layout;
}

export type Layout = Pane | Split;
export type Side = "left" | "right" | "top" | "bottom";
export interface Rect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export const GAP = 5;

export const newPane = (tabs: string[] = []): Pane => ({ type: "pane", id: crypto.randomUUID(), tabs, active: tabs[0] ?? null });

export const panes = (layout: Layout): Pane[] =>
  layout.type === "pane" ? [layout] : [...panes(layout.first), ...panes(layout.second)];

export const paneOf = (layout: Layout, tab: string) => panes(layout).find((p) => p.tabs.includes(tab));

const mapPane = (layout: Layout, id: string, change: (pane: Pane) => Layout): Layout => {
  if (layout.type === "pane") return layout.id === id ? change(layout) : layout;
  return { ...layout, first: mapPane(layout.first, id, change), second: mapPane(layout.second, id, change) };
};

/** Drops empty panes. The last one stays, even when empty. */
const tidy = (layout: Layout): Layout => {
  if (layout.type === "pane") return layout;
  const first = tidy(layout.first);
  const second = tidy(layout.second);
  if (first.type === "pane" && !first.tabs.length) return second;
  if (second.type === "pane" && !second.tabs.length) return first;
  return { ...layout, first, second };
};

const without = (layout: Layout, tab: string): Layout => {
  const pane = paneOf(layout, tab);
  if (!pane) return layout;
  const index = pane.tabs.indexOf(tab);
  const tabs = pane.tabs.filter((t) => t !== tab);
  const active = pane.active === tab ? (tabs[Math.min(index, tabs.length - 1)] ?? null) : pane.active;
  return mapPane(layout, pane.id, (p) => ({ ...p, tabs, active }));
};

export const removeTab = (layout: Layout, tab: string) => tidy(without(layout, tab));

export const activate = (layout: Layout, tab: string): Layout => {
  const pane = paneOf(layout, tab);
  return pane ? mapPane(layout, pane.id, (p) => ({ ...p, active: tab })) : layout;
};

/** Adds a tab, or moves it if it is already somewhere. `index` counts the pane's tabs before the move. */
export const placeTab = (layout: Layout, pane: string, tab: string, index = Infinity): Layout => {
  const from = panes(layout).find((p) => p.id === pane)?.tabs.indexOf(tab) ?? -1;
  const at = from >= 0 && from < index ? index - 1 : index;
  return tidy(
    mapPane(without(layout, tab), pane, (p) => ({ ...p, tabs: [...p.tabs.slice(0, at), tab, ...p.tabs.slice(at)], active: tab })),
  );
};

/** Puts a tab in a new pane beside an existing one. */
export const splitPane = (layout: Layout, pane: string, side: Side, tab: string): Layout => {
  const target = panes(layout).find((p) => p.id === pane);
  // A pane's only tab can't be split from itself.
  if (!target || (target.tabs.length === 1 && target.tabs[0] === tab)) return layout;
  const added = newPane([tab]);
  const before = side === "left" || side === "top";
  return tidy(
    mapPane(without(layout, tab), pane, (p) => ({
      type: "split",
      id: crypto.randomUUID(),
      direction: side === "left" || side === "right" ? "row" : "column",
      ratio: 0.5,
      first: before ? added : p,
      second: before ? p : added,
    })),
  );
};

export const setRatio = (layout: Layout, split: string, ratio: number): Layout => {
  if (layout.type === "pane") return layout;
  if (layout.id === split) return { ...layout, ratio: Math.min(0.9, Math.max(0.1, ratio)) };
  return { ...layout, first: setRatio(layout.first, split, ratio), second: setRatio(layout.second, split, ratio) };
};

export interface Measured {
  panes: { pane: Pane; rect: Rect }[];
  /** `area` is the whole split, which the ratio is a share of. */
  dividers: { split: Split; rect: Rect; area: Rect }[];
}

/** Whole pixels, so remote desktops stay sharp. */
export const measure = (layout: Layout, area: Rect): Measured => {
  if (layout.type === "pane") return { panes: [{ pane: layout, rect: area }], dividers: [] };
  const row = layout.direction === "row";
  const total = Math.max(0, (row ? area.width : area.height) - GAP);
  const size = Math.round(total * layout.ratio);
  const cut = (offset: number, length: number): Rect =>
    row ? { ...area, x: area.x + offset, width: length } : { ...area, y: area.y + offset, height: length };
  const first = measure(layout.first, cut(0, size));
  const second = measure(layout.second, cut(size + GAP, total - size));
  return {
    panes: [...first.panes, ...second.panes],
    dividers: [{ split: layout, rect: cut(size, GAP), area }, ...first.dividers, ...second.dividers],
  };
};

/** Which half a drop at this point takes, or null for the pane itself. */
export const dropSide = (x: number, y: number, rect: Rect): Side | null => {
  const left = (x - rect.x) / rect.width;
  const top = (y - rect.y) / rect.height;
  const edges: [Side, number][] = [["left", left], ["right", 1 - left], ["top", top], ["bottom", 1 - top]];
  const [side, distance] = edges.reduce((a, b) => (b[1] < a[1] ? b : a));
  return distance < 0.28 ? side : null;
};

export const half = (rect: Rect, side: Side | null): Rect => {
  const { x, y, width, height } = rect;
  switch (side) {
    case "left":
      return { ...rect, width: width / 2 };
    case "right":
      return { ...rect, x: x + width / 2, width: width / 2 };
    case "top":
      return { ...rect, height: height / 2 };
    case "bottom":
      return { ...rect, y: y + height / 2, height: height / 2 };
    default:
      return rect;
  }
};
