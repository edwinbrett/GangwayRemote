import type { ReactNode } from "react";
import * as api from "./api";
import { useAppearance } from "./appearance";

const ICONS: Partial<Record<api.Kind, ReactNode>> = {
  // A screen.
  rdp: <path d="M2.5 3.5h15v10h-15zM10 13.5v3M6.5 16.5h7" />,
  // One screen looking at another.
  vnc: <path d="M6.5 6.5v-3h11v8h-3M2.5 6.5h12v8h-12zM5.5 17.5h6" />,
  // A terminal in a window.
  ssh: <path d="M2.5 3.5h15v13h-15zM5.5 7.5l2.8 2.5-2.8 2.5M10.5 12.5h4" />,
  // Only the prompt.
  telnet: <path d="M3 5l5.5 5L3 15M10.5 15.5H17" />,
  // A plug with pins.
  serial: (
    <>
      <path d="M3.6 5.5h12.8a1.3 1.3 0 0 1 1.3 1.6l-1.4 6.2a1.6 1.6 0 0 1-1.5 1.2H5.2a1.6 1.6 0 0 1-1.5-1.2L2.300 7.100a1.300 1.300 0 0 1 1.300-1.600z" />
      <path d="M6.500 8.500h.01M10 8.500h.01M13.500 8.500h.01M8.200 11.500h.01M11.800 11.500h.01" strokeWidth="2" />
    </>
  ),
  // A globe.
  web: (
    <>
      <circle cx="10" cy="10" r="7.300" />
      <path d="M2.700 10h14.600M10 2.700c4.200 4.300 4.200 10.300 0 14.600M10 2.700c-4.200 4.300-4.200 10.300 0 14.600" />
    </>
  ),
  // A slanted terminal.
  powershell: <path d="M5.300 3.500h12.900l-3.500 13H1.800zM7.200 7l2.600 3-4.200 3M10 13h3" />,
  // A box in a box.
  hyperv: <path d="M2.500 2.500h15v15h-15zM7 7h6v6H7zM7 7L2.500 2.500M13 7l4.500-4.500M7 13l-4.500 4.500M13 13l4.500 4.500" />,
  // A cog.
  services: (
    <>
      <circle cx="10" cy="10" r="7" strokeWidth="2.200" strokeDasharray="2.749 2.749" />
      <circle cx="10" cy="10" r="4.700" />
    </>
  ),
  // A log.
  events: <path d="M4 2.500h12v15H4zM7 6.500h6M7 10h6M7 13.500h3.500" />,
};

/** What kind of connection it is, as an icon or as short text. */
export function KindIcon({ kind }: { kind: api.Kind }) {
  const { kinds } = useAppearance();
  const text = api.badge(kind);
  if (kinds === "text" || !ICONS[kind]) return <span className="kind">{text}</span>;
  return (
    <span className="kind drawn" title={text}>
      <svg viewBox="0 0 20 20" width="16" height="16" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
        {ICONS[kind]}
      </svg>
      <span className="unseen">{text}</span>
    </span>
  );
}
