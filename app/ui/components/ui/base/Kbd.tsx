import type { ReactNode } from "react";
import { cn } from "../cn";
import { Icon } from "./Icon";
import type { IconName } from "./Icon";

/** Spoken names for the symbol keys, so a screen reader says "Command Return", not two unknown symbols. */
const NAMES: Record<string, string> = {
  "⌘": "Command", "⇧": "Shift", "⌥": "Option", "⌃": "Control", "↵": "Return", "⌫": "Delete", "⇥": "Tab",
  "↑": "Up", "↓": "Down", "←": "Left", "→": "Right", esc: "Escape",
};
export const keyName = (k: string) => NAMES[k] ?? k;

/** The same chord in aria-keyshortcuts syntax ("Meta+Enter"), for the control the chord runs. */
const ARIA: Record<string, string> = { "⌘": "Meta", "⇧": "Shift", "⌥": "Alt", "⌃": "Control", "↵": "Enter", "⌫": "Backspace", "⇥": "Tab", esc: "Escape", "↑": "ArrowUp", "↓": "ArrowDown", "←": "ArrowLeft", "→": "ArrowRight" };
export const ariaShortcut = (keys: string[]) => keys.map((k) => ARIA[k] ?? k).join("+");

/**
 * A key chord shown next to an action (DESIGN.md: keys are visible, so people learn them by using the app).
 * Inside a control pass `decorative`: the chord is hidden from the accessible name, and the control carries
 * `aria-keyshortcuts={ariaShortcut(keys)}` instead.
 * A chord is one keycap ("⌘1"), the way the menu bar writes it; a word key ("esc") keeps a space from its neighbour.
 */
export const chordText = (keys: string[]) => keys.reduce((s, k, i) => (i > 0 && (k.length > 1 || keys[i - 1].length > 1) ? `${s} ${k}` : s + k), "");

/**
 * Keys drawn as icons, never as text: the system UI font lacks these glyphs, and one missing glyph makes WebKit load
 * its whole fallback font list into the page's process (several MB at idle; the idle memory gate counts it).
 */
const DRAWN: Record<string, IconName> = { "↵": "return" };

/** The chord's text split at drawn keys: text runs stay text, a drawn key becomes its icon. */
function capParts(keys: string[]): ReactNode[] {
  const text = chordText(keys);
  const out: ReactNode[] = [];
  let run = "";
  for (const ch of text) {
    const icon = DRAWN[ch];
    if (!icon) { run += ch; continue; }
    if (run) out.push(run);
    run = "";
    out.push(<Icon key={out.length} name={icon} size={12} className="v-kbd__icon" />);
  }
  if (run) out.push(run);
  return out;
}

export function Kbd({ keys, decorative, className }: { keys: string[]; decorative?: boolean; className?: string }) {
  return (
    <kbd className={cn("v-kbd-group", className)} aria-label={decorative ? undefined : keys.map(keyName).join(" ")} aria-hidden={decorative || undefined}>
      <kbd className="v-kbd" aria-hidden="true">{capParts(keys)}</kbd>
    </kbd>
  );
}
