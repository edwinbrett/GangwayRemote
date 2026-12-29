import { getCurrentWindow } from "@tauri-apps/api/window";
import type { ITheme } from "@xterm/xterm";
import { useSyncExternalStore } from "react";
import { isColor, standOut, textOn } from "./colors";

export const THEMES = { harbor: "Harbor", neutral: "Neutral", sand: "Sand", forest: "Forest", contrast: "High contrast" };
export type Theme = keyof typeof THEMES;
export const ACCENTS = { "#076ae1": "Blue", "#0b7a75": "Teal", "#2e7d32": "Green", "#b45309": "Amber", "#c2314a": "Red", "#b0307f": "Pink", "#7145d6": "Violet", "#5b6675": "Gray" };

export interface Appearance {
  mode: "system" | "light" | "dark";
  theme: Theme;
  accent: string;
  /** How the list shows what kind of connection it is. */
  kinds: "icons" | "text";
  /** Dark whatever the app is, or in its colors. */
  terminal: "dark" | "match";
}

export const DEFAULTS: Appearance = { mode: "system", theme: "harbor", accent: "#076ae1", kinds: "icons", terminal: "dark" };

const KEY = "appearance";
const systemDark = window.matchMedia("(prefers-color-scheme: dark)");
const listeners = new Set<() => void>();

function load(): Appearance {
  let saved: Partial<Appearance> = {};
  try {
    saved = JSON.parse(localStorage.getItem(KEY) ?? "{}") ?? {};
  } catch {
    // Unreadable is as good as never set.
  }
  const one = <T extends string>(value: unknown, of: readonly T[], otherwise: T) => (of.includes(value as T) ? (value as T) : otherwise);
  return {
    mode: one(saved.mode, ["system", "light", "dark"], DEFAULTS.mode),
    theme: one(saved.theme, Object.keys(THEMES) as Theme[], DEFAULTS.theme),
    accent: isColor(saved.accent) ? saved.accent.toLowerCase() : DEFAULTS.accent,
    kinds: one(saved.kinds, ["icons", "text"], DEFAULTS.kinds),
    terminal: one(saved.terminal, ["dark", "match"], DEFAULTS.terminal),
  };
}

let current = load();
/** What the title bar follows. */
let framed: Appearance["mode"] = "system";

export const isDark = () => (current.mode === "system" ? systemDark.matches : current.mode === "dark");

function apply() {
  const root = document.documentElement;
  root.dataset.theme = current.theme;
  root.dataset.terminal = current.terminal;
  root.style.colorScheme = current.mode === "system" ? "" : current.mode;
  // The default color has marks chosen by hand.
  const own = current.accent !== DEFAULTS.accent;
  const set = (name: string, value: string) => (own ? root.style.setProperty(name, value) : root.style.removeProperty(name));
  set("--accent", current.accent);
  set("--on-accent", textOn(current.accent));
  // Against the least favorable backgrounds of all themes.
  set("--accent-mark", `light-dark(${standOut(current.accent, "#dfe5ec", 3)}, ${standOut(current.accent, "#38423a", 3)})`);
  if (framed !== current.mode) {
    framed = current.mode;
    getCurrentWindow()
      .setTheme(framed === "system" ? null : framed)
      .catch(() => {});
  }
  listeners.forEach((listener) => listener());
}

/** Every window looks the same, and so does the next start. */
export function setAppearance(change: Partial<Appearance>) {
  current = { ...current, ...change };
  localStorage.setItem(KEY, JSON.stringify(current));
  apply();
}

/** Before anything is drawn. */
export function startAppearance() {
  apply();
  window.addEventListener("storage", (event) => {
    if (event.key !== KEY) return;
    current = load();
    apply();
  });
  systemDark.addEventListener("change", () => listeners.forEach((listener) => listener()));
}

export const onAppearance = (listener: () => void) => {
  listeners.add(listener);
  return () => void listeners.delete(listener);
};
export const useAppearance = () => useSyncExternalStore(onAppearance, () => current);
export const useDark = () => useSyncExternalStore(onAppearance, isDark);

/** For a terminal in this element, which has the colors of the theme. */
export function terminalTheme(element: HTMLElement): { theme: ITheme; minimumContrastRatio: number } {
  if (current.terminal === "dark") {
    return { theme: { background: "#11161d", foreground: "#dee5ee", cursor: "#5aa2ff", selectionBackground: "#1d4680" }, minimumContrastRatio: 1 };
  }
  const style = getComputedStyle(element);
  const base: ITheme = { background: style.backgroundColor, foreground: style.color, cursor: style.caretColor, cursorAccent: style.backgroundColor };
  if (isDark()) return { theme: { ...base, selectionBackground: "#7d8ea355" }, minimumContrastRatio: 1 };
  return {
    theme: {
      ...base,
      selectionBackground: "#6b87a855",
      black: "#24292f",
      red: "#b3261e",
      green: "#1a7032",
      yellow: "#805a00",
      blue: "#0a58ca",
      magenta: "#7a3fc4",
      cyan: "#0c6a82",
      white: "#57606a",
      brightBlack: "#606a76",
      brightRed: "#c4302b",
      brightGreen: "#1f7a3a",
      brightYellow: "#8f6500",
      brightBlue: "#1a66d6",
      brightMagenta: "#8a4fd6",
      brightCyan: "#0f7892",
      brightWhite: "#24292f",
    },
    // Many programs assume a dark background.
    minimumContrastRatio: 4.5,
  };
}
