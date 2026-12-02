import type { RunInput } from "../../ipc";
import { S } from "../../../strings";

/** The shortest ask a run starts with: the deliver workflow refuses less, and the core's start check says the same
 *  (`MIN_ASK_CHARS`). A test pins this to the workflow's own number. */
export const MIN_ASK = 10;

export type Draft = { repo: string; ask: string; base: string; rounds: string; maxInFlight: string };
export type Errors = Partial<Record<keyof Draft, string>>;

const int = (s: string) => (/^\d+$/.test(s.trim()) ? Number(s.trim()) : NaN);

/** Something was typed, and it is under the engine's minimum. The person is never asked to write more: the Start
 *  screen hands a short ask to the Director-General, who drafts the run. It is never sent to the engine as it is. */
export const isShortAsk = (ask: string): boolean => {
  const n = Array.from(ask.trim()).length;
  return n > 0 && n < MIN_ASK;
};

/** The same limits the core enforces (1..3 rounds, 1..16 workers, non-empty ask), so a bad value never leaves the form.
 *  A short ask is not an error here (see `isShortAsk`); `toInput` is only ever called with one that is long enough. */
export function validate(d: Draft): Errors {
  const e: Errors = {};
  if (!d.repo.trim()) e.repo = S.home.errRepo;
  if (!d.ask.trim()) e.ask = S.home.errAsk;
  if (!d.base.trim()) e.base = S.home.errBase;
  const r = int(d.rounds);
  if (!(r >= 1 && r <= 3)) e.rounds = S.home.errRounds;
  const f = int(d.maxInFlight);
  if (!(f >= 1 && f <= 16)) e.maxInFlight = S.home.errInFlight;
  return e;
}

export const toInput = (d: Draft): RunInput => ({
  ask: d.ask,
  maxRounds: int(d.rounds),
  base: d.base.trim(),
  maxInFlight: int(d.maxInFlight),
  campaign: null,
});
