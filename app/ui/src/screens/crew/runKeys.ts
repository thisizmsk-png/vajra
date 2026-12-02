// P-01: what one key press sends to a run's terminal once the human has taken it over. Only keys a Claude Code prompt
// needs (text, Enter, Backspace, Tab, the arrows) are mapped; anything with Cmd, Ctrl or Alt is the app's, never the
// run's, and Escape leaves the terminal instead of reaching the run, so the keyboard is never trapped.

export type KeyLike = { key: string; metaKey?: boolean; ctrlKey?: boolean; altKey?: boolean };

const NAMED: Record<string, string> = {
  Enter: "\r",
  Backspace: "\x7f",
  Tab: "\t",
  ArrowUp: "\x1b[A",
  ArrowDown: "\x1b[B",
  ArrowRight: "\x1b[C",
  ArrowLeft: "\x1b[D",
};

/** The bytes for one key press, or null when the key is not the run's (the app or the browser keeps it). */
export function keyBytes(e: KeyLike): string | null {
  if (e.metaKey || e.ctrlKey || e.altKey) return null;
  if (e.key in NAMED) return NAMED[e.key];
  // One printable character (a letter, digit, space or symbol); `key` names like "Shift" or "F5" are longer.
  return [...e.key].length === 1 && e.key >= " " ? e.key : null;
}
