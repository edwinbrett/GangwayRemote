// What typing in one terminal means for the others that are broadcast to.

/** Answers a terminal gives by itself: device and cursor reports, focus, settings and colours. */
const REPORT = /^\x1b(\[[?>]?[\d;]*(\$y|[cnRtIO])$|[P\]].)/s;
/** These point at a place on one screen. */
const MOUSE = /^\x1b\[(<|M)/;

/** Whether someone typed or pasted this. Every terminal gives its own answers. */
export const isTyped = (data: string) => !REPORT.test(data) && !MOUSE.test(data);

export interface Modes {
  applicationCursorKeysMode: boolean;
  bracketedPasteMode: boolean;
}

/** The same input for another terminal, whose program may want arrow keys and pastes differently. */
export function inputFor(data: string, modes: Modes): string {
  const key = /^\x1b[[O]([ABCDHF])$/.exec(data);
  if (key) return `\x1b${modes.applicationCursorKeysMode ? "O" : "["}${key[1]}`;
  const paste = /^\x1b\[200~(.*)\x1b\[201~$/s.exec(data);
  return paste && !modes.bracketedPasteMode ? paste[1] : data;
}
