// The core's refusal of a folder chosen at Add project, kept beside the pick that caused it (keyed by the pick's id) so
// the launcher can say it next to the path at once. Not a route param: a long refusal does not belong in the address.
const refusals = new Map<string, string>();

export function rememberRefusal(pick: string, text: string): void {
  refusals.set(pick, text);
  // A few picks in a session is all this ever holds; drop the oldest past a small cap.
  while (refusals.size > 8) refusals.delete(refusals.keys().next().value as string);
}

export const refusalFor = (pick: string | undefined): string => (pick ? refusals.get(pick) ?? "" : "");
