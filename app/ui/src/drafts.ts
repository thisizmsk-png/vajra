// What you have typed and not sent, kept for the session by where you typed it. A message box lives in a screen, and
// a screen is unmounted when you look at another tab: without this, going to Board and back emptied the box. Kept in
// memory only (never written to disk), and dropped when the core is swapped.
import { useCallback, useState } from "react";
import { onTransportReset } from "./ipc";

const drafts = new Map<string, string>();
onTransportReset(() => drafts.clear());

export const readDraft = (key: string): string => drafts.get(key) ?? "";
export const writeDraft = (key: string, v: string) => void (v ? drafts.set(key, v) : drafts.delete(key));

/** `useState("")` whose value outlives the component. `key` null keeps it in the component only. */
export function useDraft(key: string | null): [string, (v: string | ((now: string) => string)) => void] {
  const [v, setV] = useState(() => (key ? readDraft(key) : ""));
  const set = useCallback((next: string | ((now: string) => string)) => {
    setV((now) => {
      const n = typeof next === "function" ? next(now) : next;
      if (key) writeDraft(key, n);
      return n;
    });
  }, [key]);
  return [v, set];
}
