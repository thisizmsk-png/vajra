import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { ClipboardEvent, KeyboardEvent, ReactNode } from "react";
import { Button, Section, Text } from "../../../components/ui/base";
import { TerminalPane } from "../../../components/ui/desktop";
import { S } from "../../../strings";
import { api, errorText } from "../../ipc";
import type { StreamWindow } from "../../ipc";
import { onChangedPaced, usePoll } from "../../projects/poll";
import { appendTail } from "./streamAppend";
import { keyBytes } from "./runKeys";

const POLL_MS = 1000;
const EVENT_MIN_GAP_MS = 500;
const HEIGHT = 360;
const ROW = 18;
const VISIBLE = HEIGHT / ROW;
/** Rows held on each side of the view. The window is `VISIBLE + 2 * MARGIN` rows, a few hundred at most, whatever the stream's length. */
const MARGIN = 100;
/** Fetch the next window once the view comes within this many rows of an edge that has more beyond it. */
const EDGE = MARGIN / 2;
const WINDOW_ROWS = VISIBLE + 2 * MARGIN;
/** A following pane appends this many times, then reads a whole window once, which also brings `first_seq` up to date. */
const RESYNC_EVERY = 30;

/**
 * One worker's output: the core serves a window of rows and the view holds only that window. With `takeOver` (a run's
 * own terminal, P-01) it also carries the Take over banner: read only until the human clicks Take over, then their keys
 * go to the run until they hand back.
 */
export function StreamTab({ stream, live = true, takeOver }: { stream: string; live?: boolean; takeOver?: { waiting?: boolean } }) {
  const [win, setWin] = useState<StreamWindow | null>(null);
  const [following, setFollowing] = useState(true);
  const [err, setErr] = useState("");
  const [pin, setPin] = useState(0);
  const winRef = useRef<StreamWindow | null>(null);
  const followRef = useRef(true);
  const view = useRef({ start: 0, end: 0 });
  const busy = useRef(false);
  /** Bumped by Jump to latest: a response that began before it belongs to the old window and is dropped. */
  const gen = useRef(0);
  /** The `from` the view most recently asked for (null = the tail). A response for any other `from` is stale. */
  const want = useRef<number | null | undefined>(undefined);
  const queued = useRef(false);
  /** The `from` of a scroll request that has not been answered yet: a background refresh re-asks for it, never for the old window's start. */
  const nav = useRef<number | null>(null);
  /** The last numeric request that was answered, and the first row held after it. Asking again for the same `from` while the held window has not moved is a loop (a lost prefix is answered with later rows and `gap`). */
  const answered = useRef<{ from: number; held0: number } | null>(null);
  /** The first row held after a request whose prefix the core had lost (it answered with later rows and `gap`). The poll re-reads from that held start; its answer carries no `gap` of its own, so it must not clear the notice or the guard above. */
  const lostHeld0 = useRef<number | null>(null);
  /** The latest `reconcile`, for `fetchWin` to re-check the view once an answer lands (an answer does not re-render the list's range). */
  const reconcileRef = useRef<() => void>(() => {});

  /** Appends since the last whole-window read. `first_seq` only moves when a whole window is read, so it is refreshed every `RESYNC_EVERY`. */
  const appended = useRef(0);

  /**
   * Following the live end with a window in hand: ask only for the lines after the last one held and append them (a poll
   * that finds nothing new costs a few bytes, not a window). Any miss, error or resync falls back to a whole window.
   */
  const read = useCallback(async (from: number | null): Promise<StreamWindow> => {
    const held = winRef.current;
    const last = held?.lines[held.lines.length - 1]?.seq;
    if (from === null && held && last !== undefined && appended.current < RESYNC_EVERY) {
      try {
        const next = appendTail(held, await api.tail(stream, last), WINDOW_ROWS);
        if (next) { appended.current += 1; return next; }
      } catch { /* a whole window below answers, or reports the failure itself */ }
    }
    appended.current = 0;
    return api.streamWindow(stream, from, WINDOW_ROWS);
  }, [stream]);

  const fetchWin = useCallback(async (from: number | null) => {
    want.current = from;
    if (busy.current) { queued.current = true; return; }
    busy.current = true;
    const g = gen.current;
    try {
      let w = await read(from);
      if (g !== gen.current || want.current !== from) return;
      setErr("");
      const first = w.lines[0]?.seq;
      // A poll re-reading the held start of a lost-prefix window: same rows, still short of what was asked, so still a gap.
      const rereadOfLost = from !== null && first !== undefined && lostHeld0.current === first && from === first;
      if (rereadOfLost) w = { ...w, gap: true };
      winRef.current = w;
      if (nav.current === from) nav.current = null;
      if (from !== null && first !== undefined && !rereadOfLost) {
        answered.current = { from, held0: first };
        lostHeld0.current = w.gap && from < first ? first : null;
      } else if (from === null || first === undefined) {
        // The tail (or an empty answer) replaced the held window: an earlier numeric answer no longer describes it, so a
        // later return to the same `from` must be asked again.
        answered.current = null;
        lostHeld0.current = null;
      }
      setWin(w);
      // The view may still lie outside what came back (a short, byte-capped window): look again with the new window.
      setTimeout(() => reconcileRef.current(), 0);
    } catch (e) {
      if (g === gen.current) setErr(errorText(e));
    } finally {
      if (g === gen.current) {
        busy.current = false;
        if (queued.current) { queued.current = false; void fetchWin(want.current ?? null); }
      }
    }
  }, [stream, read]);

  /** Re-read what the view is on: the tail while following, otherwise the rows from the held start. */
  const refresh = useCallback(() => {
    const w = winRef.current;
    void fetchWin(followRef.current || !w ? null : nav.current ?? w.lines[0]?.seq ?? w.first_seq);
  }, [fetchWin]);

  useEffect(() => {
    refresh();
    // Hidden window: nothing is drawn. The core keeps the log; one read on showing again catches up.
    return onChangedPaced(EVENT_MIN_GAP_MS, refresh, (p) => {
      const streams = (p as { streams?: unknown } | null)?.streams;
      return !Array.isArray(streams) || streams.includes(stream);
    });
  }, [stream, refresh]);
  // A live worker's stream is polled (output can outrun the events); a finished one only on events.
  usePoll(refresh, POLL_MS, live);

  /**
   * Ask for the rows around the view when it nears an edge of the held window that has more beyond it. Row i is seq `first_seq + i`.
   * The core may answer with fewer than `WINDOW_ROWS` (a window is also capped by bytes), so the rows kept before the view shrink
   * to what the last answer could hold on each side: a short window must still reach the visible rows.
   */
  const reconcile = useCallback(() => {
    const w = winRef.current;
    const { start, end } = view.current;
    if (followRef.current || !w || w.lines.length === 0) return;
    const held0 = w.lines[0].seq, held1 = w.lines[w.lines.length - 1].seq;
    const s0 = w.first_seq + start, s1 = w.first_seq + end - 1;
    const needLeft = !w.at_start && s0 - EDGE < held0;
    const needRight = !w.at_end && s1 + EDGE > held1;
    if (!needLeft && !needRight) return;
    const short = !w.at_end && w.lines.length < WINDOW_ROWS;
    const margin = short ? Math.min(MARGIN, Math.max(0, Math.floor((w.lines.length - VISIBLE) / 2))) : MARGIN;
    const from = Math.max(w.first_seq, s0 - margin);
    // An answered request that left the held window where it was made no progress: its rows are gone for good (the gap notice says so).
    if (answered.current?.from === from && answered.current.held0 === held0) return;
    if (from !== held0) { nav.current = from; void fetchWin(from); }
  }, [fetchWin]);
  reconcileRef.current = reconcile;

  const onRange = useCallback((start: number, end: number, atBottom: boolean) => {
    view.current = { start, end };
    followRef.current = atBottom;
    setFollowing(atBottom);
    reconcile();
  }, [reconcile]);

  /** Back to the live tail: forget the held window and read the newest rows. */
  const jumpLatest = () => {
    gen.current += 1;
    busy.current = false;
    queued.current = false;
    nav.current = null;
    answered.current = null;
    lostHeld0.current = null;
    followRef.current = true;
    winRef.current = null;
    setFollowing(true);
    setWin(null);
    setPin((n) => n + 1);
    void fetchWin(null);
  };

  const text = useMemo(() => (win ? win.lines.map((l) => l.text) : []), [win]);
  const total = win ? Math.max(0, win.head_seq - win.first_seq + 1) : 0;
  const windowStart = win && win.lines.length ? win.lines[0].seq - win.first_seq : 0;
  // Each line sits at its own seq (row = seq - first_seq), so a hole inside the window leaves blank rows and nothing shifts.
  const rowAt = useMemo(() => {
    if (!win) return undefined;
    const by = new Map<number, string>();
    for (const l of win.lines) by.set(l.seq, l.text);
    const first = win.first_seq;
    return (i: number) => by.get(first + i);
  }, [win]);
  const pane = (taken?: boolean) => (
    <TerminalPane key={pin} lines={text} total={total} windowStart={windowStart} rowAt={rowAt} origin={win?.first_seq} onRange={onRange}
      label={takeOver ? (taken ? S.control.termTaken : undefined) : S.crew.streamLabel} takenOver={taken} height={HEIGHT} />
  );
  return (
    <Section title={S.crew.stream}>
      {err && <div role="alert"><Text variant="body-sm">{S.crew.streamFailed} {err}</Text></div>}
      {win?.gap && <Text variant="body-sm" muted>{S.crew.windowGap}</Text>}
      {!following && <Text variant="body-sm" muted>{S.crew.historyView}</Text>}
      {takeOver && <TakeOver stream={stream} live={live} waiting={!!takeOver.waiting} onKeys={() => { if (!followRef.current) jumpLatest(); else void fetchWin(null); }}>{pane}</TakeOver>}
      <div className="v-crew__actions">
        <Button size="sm" variant="ghost" onClick={jumpLatest}>{S.crew.jumpLatest}</Button>
      </div>
      {takeOver ? null : text.length === 0 && !err ? (
        <Text variant="body-sm" muted>{S.crew.noStream}</Text>
      ) : pane()}
    </Section>
  );
}

/**
 * Take over and hand-back calls for one stream go to the core one after another, across panes: a hand-back queued when
 * a pane closes always lands before a Take over from a pane reopened on the same stream, so the two never cross.
 */
const takeOverQueue = new Map<string, Promise<unknown>>();
function takeOverInOrder(stream: string, on: boolean): Promise<unknown> {
  const next = (takeOverQueue.get(stream) ?? Promise.resolve()).catch(() => {}).then(() => api.takeOver(stream, on));
  takeOverQueue.set(stream, next);
  next.then(() => {}, () => {}).finally(() => { if (takeOverQueue.get(stream) === next) takeOverQueue.delete(stream); });
  return next;
}

/**
 * The Take over banner and the run's terminal under it (P-01). Keys reach the run only after the human's own click, only
 * while the core has Take over on for this stream, and only through `run_input`, which the core refuses otherwise.
 * Escape leaves the terminal (WCAG 2.1.2): the focus goes back to Hand back, never trapped. Leaving the pane hands back.
 */
function TakeOver({ stream, live, waiting, onKeys, children }: { stream: string; live: boolean; waiting: boolean; onKeys: () => void; children: (taken: boolean) => ReactNode }) {
  const C = S.control;
  const [taken, setTaken] = useState(false);
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState("");
  const term = useRef<HTMLDivElement>(null);
  const bar = useRef<HTMLDivElement>(null);
  const takenRef = useRef(false);
  // Keys are sent one after another, in order: a later key never overtakes an earlier one.
  const chain = useRef<Promise<unknown>>(Promise.resolve());

  // Whether a Take over is on its way to the core, and which stream this pane still shows (null once it has gone).
  const pendingOn = useRef(false);
  const shown = useRef<string | null>(stream);

  const set = async (on: boolean) => {
    const s = stream;
    setBusy(true);
    setNote("");
    if (on) pendingOn.current = true;
    try {
      await takeOverInOrder(s, on);
      // The pane left (or moved to another stream) while the call was out: its cleanup already queued the hand-back.
      if (shown.current !== s) return;
      takenRef.current = on;
      setTaken(on);
      if (on) requestAnimationFrame(() => term.current?.querySelector<HTMLElement>("[tabindex]")?.focus());
    } catch (e) {
      if (shown.current === s) setNote((on ? C.takeOverFailed : C.handBackFailed)(errorText(e)));
    } finally {
      if (on) pendingOn.current = false;
      if (shown.current === s) setBusy(false);
    }
  };
  // The run's terminal never stays taken over behind the human's back: leaving the pane, or the run ending, hands it
  // back, and so does a Take over still on its way when the pane leaves. The hand-back is queued behind it, before
  // any Take over from a pane opened later on the same stream.
  useEffect(() => {
    shown.current = stream;
    return () => {
      shown.current = null;
      if (takenRef.current || pendingOn.current) void takeOverInOrder(stream, false).catch(() => {});
      takenRef.current = false;
    };
  }, [stream]);
  useEffect(() => { if (!live && takenRef.current) { takenRef.current = false; setTaken(false); } }, [live]);

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    if (!taken) return;
    if (e.key === "Escape") { e.preventDefault(); bar.current?.querySelector<HTMLElement>("button")?.focus(); return; }
    const bytes = keyBytes(e);
    if (bytes === null) return;
    e.preventDefault();
    chain.current = chain.current.then(() => api.runInput(stream, bytes).then(onKeys, (err) => setNote(C.keysFailed(errorText(err)))));
  };
  const onPaste = (e: ClipboardEvent<HTMLDivElement>) => {
    if (!taken) return;
    const text = e.clipboardData.getData("text/plain").slice(0, 4096);
    if (!text) return;
    e.preventDefault();
    // The core sends a paste as one bracketed paste with its control bytes dropped, so it is text and never keys.
    chain.current = chain.current.then(() => api.runInput(stream, text, true).then(onKeys, (err) => setNote(C.keysFailed(errorText(err)))));
  };

  return (
    <>
      <div ref={bar} className={taken ? "v-takeover v-takeover--on" : "v-takeover"} role="region" aria-label={C.termLabel}>
        <div className="v-takeover__text">
          {waiting && !taken && <Text variant="body-sm"><strong>{C.promptWaiting}</strong></Text>}
          <Text variant="body-sm" muted={!taken}>{!live ? C.notLive : taken ? C.takenOver : C.takeOverHint}</Text>
        </div>
        {taken
          ? <Button size="sm" variant="secondary" busy={busy} onClick={() => void set(false)}>{C.handBack}</Button>
          : <Button size="sm" variant={waiting ? "primary" : "secondary"} busy={busy} disabled={!live} onClick={() => void set(true)}>{C.takeOver}</Button>}
      </div>
      {note && <p role="alert" className="v-crew__reason">{note}</p>}
      <div ref={term} className={taken ? "v-takeover__term v-takeover__term--on" : "v-takeover__term"} onKeyDown={onKeyDown} onPaste={onPaste}>
        {children(taken)}
      </div>
      <p className="v-sr" aria-live="polite">{taken ? C.termTaken : ""}</p>
    </>
  );
}
