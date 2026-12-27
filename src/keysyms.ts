/** Turns keys into X11 keysyms, which say what a key types here, whatever the server's keyboard is. */

const NAMED: Record<string, number> = {
  Backspace: 0xff08, Tab: 0xff09, Enter: 0xff0d, Pause: 0xff13, ScrollLock: 0xff14, Escape: 0xff1b,
  Home: 0xff50, ArrowLeft: 0xff51, ArrowUp: 0xff52, ArrowRight: 0xff53, ArrowDown: 0xff54, PageUp: 0xff55, PageDown: 0xff56, End: 0xff57,
  PrintScreen: 0xff61, Insert: 0xff63, ContextMenu: 0xff67, Delete: 0xffff,
};
/** The left one of each. The right one is the next number. */
const MODIFIERS: Record<string, number> = { Shift: 0xffe1, Control: 0xffe3, Alt: 0xffe9, Meta: 0xffeb };

type Key = Pick<KeyboardEvent, "key" | "code" | "location">;

/** Undefined for keys that type nothing by themselves, such as Caps Lock: letters already arrive as capitals. */
export function keysym({ key, location }: Key): number | undefined {
  if (key in MODIFIERS) return MODIFIERS[key] + (location === 2 ? 1 : 0);
  const f = key.match(/^F(\d\d?)$/);
  if (f) return 0xffbd + Number(f[1]);
  if (key in NAMED) return NAMED[key];
  const [character, more] = key;
  if (!character || more) return undefined;
  const point = character.codePointAt(0)!;
  return (point >= 0x20 && point < 0x7f) || (point >= 0xa0 && point <= 0xff) ? point : 0x01000000 + point;
}

/** Remembers what each key sent, as letting go of Shift first changes what a key types. */
export function keyboard(send: (keysym: number, down: boolean) => void) {
  const held = new Map<string, number>();
  const release = (code: string) => {
    const symbol = held.get(code);
    held.delete(code);
    if (symbol !== undefined) send(symbol, false);
  };
  return {
    press(event: Key, down: boolean) {
      if (!down) {
        release(event.code);
        // macOS doesn't say when other keys go up while Command is down.
        if (event.key === "Meta") [...held.keys()].forEach(release);
        return;
      }
      // AltGr picks a character, which is sent as such. Windows also reports a Ctrl for it.
      if (event.key === "AltGraph") return release("ControlLeft");
      const symbol = keysym(event);
      if (symbol === undefined) return;
      const before = held.get(event.code);
      if (before !== undefined && before !== symbol) release(event.code);
      held.set(event.code, symbol);
      send(symbol, true);
    },
    /** For when the server is told to let go of everything. */
    clear: () => held.clear(),
  };
}
