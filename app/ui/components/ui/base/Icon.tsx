import type { ReactNode } from "react";
import { cn } from "../cn";

/**
 * The Graphite icon set (DESIGN.md): one authored set on a 16 px grid, 1.5 px stroke, round caps and joins,
 * `currentColor`. Icons are always decorative here: the text beside them, or the control's label, names the thing.
 * The set holds only icons the app uses; add one when a screen needs it, drawn on the same grid.
 */
export const ICONS = {
  home: <path d="M2.5 7 8 2.5 13.5 7v6.5h-4V10h-3v3.5h-4Z" />,
  run: <path d="M5 3.2v9.6l7.5-4.8Z" />,
  crew: <><circle cx="8" cy="3.6" r="1.6" /><circle cx="3.8" cy="12.4" r="1.6" /><circle cx="12.2" cy="12.4" r="1.6" /><path d="M8 5.2V8M3.8 10.8V8h8.4v2.8" /></>,
  chat: <path d="M2.5 3.5h11v7h-6l-3 2.5v-2.5h-2Z" />,
  inbox: <><path d="M2.5 9.5 4 3.5h8l1.5 6v4h-11Z" /><path d="M2.5 9.5h3.2l.8 1.5h3l.8-1.5h3.2" /></>,
  history: <><path d="M2.8 8a5.2 5.2 0 1 0 1.5-3.7" /><path d="M2.5 2.8v2.4h2.4" /><path d="M8 5.2V8l2 1.3" /></>,
  settings: <><circle cx="8" cy="8" r="2" /><path d="M8 1.8v1.6M8 12.6v1.6M1.8 8h1.6M12.6 8h1.6M3.6 3.6l1.1 1.1M11.3 11.3l1.1 1.1M3.6 12.4l1.1-1.1M11.3 4.7l1.1-1.1" /></>,
  search: <><circle cx="7" cy="7" r="4.2" /><path d="m10.2 10.2 3.3 3.3" /></>,
  chevron: <path d="m6 4.5 3.5 3.5L6 11.5" />,
  chevronDown: <path d="m4.5 6 3.5 3.5L11.5 6" />,
  check: <path d="m3.5 8.3 2.8 2.7 6.2-6.5" />,
  redirect: <><path d="M3 12.5V9a3 3 0 0 1 3-3h7" /><path d="m10.5 3.5 2.5 2.5-2.5 2.5" /></>,
  // Load again: an open circle with its arrow at the top right (history's clock hands are what tell the two apart).
  refresh: <><path d="M13.2 8a5.2 5.2 0 1 1-1.5-3.7" /><path d="M13.5 2.8v2.4h-2.4" /></>,
  stop: <rect x="4" y="4" width="8" height="8" rx="1.5" />,
  close: <path d="m4.5 4.5 7 7m0-7-7 7" />,
  terminal: <><rect x="1.8" y="2.8" width="12.4" height="10.4" rx="1.5" /><path d="m4.5 6.3 2 1.7-2 1.7M8 10h3.5" /></>,
  file: <><path d="M4 1.8h5l3 3v9.4H4Z" /><path d="M9 1.8v3h3" /></>,
  /** A folder in the Files tree. */
  folder: <path d="M1.8 4.2a1.2 1.2 0 0 1 1.2-1.2h3l1.5 1.7H13a1.2 1.2 0 0 1 1.2 1.2v6.9a1.2 1.2 0 0 1-1.2 1.2H3a1.2 1.2 0 0 1-1.2-1.2Z" />,
  branch: <><circle cx="4.5" cy="3.8" r="1.5" /><circle cx="4.5" cy="12.2" r="1.5" /><circle cx="11.5" cy="5.5" r="1.5" /><path d="M4.5 5.3v5.4M11.5 7c0 2.5-3 2.6-6.4 4.1" /></>,
  plus: <path d="M8 3v10M3 8h10" />,
  phone: <><rect x="4.2" y="1.8" width="7.6" height="12.4" rx="1.6" /><path d="M7 11.8h2" /></>,
  /** The project column (shell B): a frame with its left pane marked. */
  panelLeft: <><rect x="1.8" y="2.8" width="12.4" height="10.4" rx="1.5" /><path d="M6 2.8v10.4" /></>,
  /** The inspector: a frame with its right pane marked. */
  panelRight: <><rect x="1.8" y="2.8" width="12.4" height="10.4" rx="1.5" /><path d="M10 2.8v10.4" /></>,
  board: <><rect x="1.8" y="2.8" width="12.4" height="10.4" rx="1.5" /><path d="M6 2.8v10.4M10 2.8v10.4" /></>,
  director: <><circle cx="8" cy="5" r="2.4" /><path d="M3.2 13.5c.6-2.6 2.5-4 4.8-4s4.2 1.4 4.8 4" /></>,
  /** A note on a dense row (a worker that ran on another model, or a provider error): the words sit beside it for readers. */
  alert: <><path d="M8 2.2 14.2 13H1.8Z" /><path d="M8 6.5v2.8M8 11.2v.1" /></>,
  // The Return key (↵) for key caps: the system UI font has no such glyph, and asking for one makes WebKit load its
  // whole fallback font list (about 25 fonts, several MB) into the page's process.
  return: <><path d="M12.5 3.5v4a2 2 0 0 1-2 2H3.5" /><path d="m6 7-2.5 2.5L6 12" /></>,
} satisfies Record<string, ReactNode>;
export type IconName = keyof typeof ICONS;

export function Icon({ name, size = 16, className }: { name: IconName; size?: 12 | 16; className?: string }) {
  return (
    <svg className={cn("v-icon", className)} width={size} height={size} viewBox="0 0 16 16" fill="none" stroke="currentColor"
      strokeWidth={size === 12 ? 2 : 1.5} strokeLinecap="round" strokeLinejoin="round" aria-hidden="true" focusable="false">
      {ICONS[name]}
    </svg>
  );
}
