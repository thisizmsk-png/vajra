// When a run counts as stalled. Its own module so the project list (in the start bundle) can ask without loading the
// Workers screen's stream parsing; `crewLive` re-exports all of it, so this stays the one place the rule lives.

/** Nothing new for this long while a run is live counts as stalled (an agent that works writes far more often). */
export const STALL_MS = 30 * 60 * 1000;
/** The view watches a live run this long before calling it silent: the first reads of a stream need a moment. */
export const WATCH_MS = 60 * 1000;

/**
 * A run has stalled when something still says it is working but nothing is: no live process exists for the run, or the
 * run is live and no working worker's stream has grown for `STALL_MS` (and the view has watched long enough to know).
 * `canTell` is false when no working worker writes a stream (only the core's own workers are working): then a live run
 * is never called silent, since nothing here could see it work. Returns when the last activity was (ms, null when
 * unknown), or undefined when the run has not stalled.
 */
export function stalledSince(o: { working: boolean; live: boolean; canTell: boolean; lastMs: number | null; watchedMs: number; activeNow: boolean; now: number }): number | null | undefined {
  if (!o.working || o.activeNow) return undefined;
  if (!o.live) return o.lastMs;
  if (o.canTell && o.lastMs !== null && o.watchedMs >= WATCH_MS && o.now - o.lastMs >= STALL_MS) return o.lastMs;
  return undefined;
}

/**
 * A run listed as running, seen from outside its Workers screen (the sessions list, the Review page): `stalledSince` for
 * a run nothing here watches, where no process of this app runs it. A run started outside the app has no process here
 * either, so one whose own record moved in the last `STALL_MS` is not called stalled. `live` null: the app's live runs
 * could not be read, and nothing is claimed.
 */
export function runStalled(o: { running: boolean; live: boolean | null; lastMs: number | null; now: number }): boolean {
  if (o.live === null || !o.running) return false;
  if (!o.live && o.lastMs !== null && o.now - o.lastMs < STALL_MS) return false;
  return stalledSince({ working: true, live: o.live, canTell: false, lastMs: o.lastMs, watchedMs: 0, activeNow: false, now: o.now }) !== undefined;
}
