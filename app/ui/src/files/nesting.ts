// How deeply a Markdown text nests, counted before it is lexed. marked's lexer recurses once per nested blockquote or
// list level, so a file of a few hundred thousand `>` (well under the text cap) can overflow the stack inside it, before
// the renderer's own depth cap applies. Small and pure: the viewer imports it eagerly; the renderer stays a chunk.

/** Nesting past this is shown as source, never lexed. Matches the renderer's own cap (`MAX_DEPTH` in Markdown). */
export const MAX_NESTING = 24;

/** The deepest nesting any line opens: blockquote markers (`>`, spaces between allowed) plus list levels by indent
 * (every 2 columns of leading space before a list marker, tabs as 4), counted on the raw text in one pass. Inline
 * marks also nest, so a line of many emphasis openers counts too (pairs of `*` or `_`, and `[` for links). */
export function nestingDepth(text: string): number {
  let max = 0;
  let start = 0;
  while (start <= text.length) {
    let end = text.indexOf("\n", start);
    if (end < 0) end = text.length;
    let i = start;
    let col = 0;
    let quotes = 0;
    // Leading indentation and `>` markers, in any mix.
    for (; i < end; i++) {
      const c = text.charCodeAt(i);
      if (c === 32) col++;
      else if (c === 9) col += 4;
      else if (c === 62) quotes++;
      else break;
    }
    let depth = quotes;
    const ch = text[i];
    if ((ch === "-" || ch === "*" || ch === "+" || (ch >= "0" && ch <= "9")) && col > 0) depth += Math.floor(col / 2);
    // Inline openers on the line: a run of the same mark counts once per pair, brackets once each.
    let marks = 0;
    let run = 0;
    let prev = "";
    for (let j = i; j < end; j++) {
      const m = text[j];
      if (m === "[") marks++;
      if (m === "*" || m === "_") run = m === prev ? run + 1 : 1;
      else run = 0;
      if (run === 2) { marks++; run = 0; }
      prev = m;
    }
    depth = Math.max(depth, marks);
    if (depth > max) {
      max = depth;
      if (max > MAX_NESTING) return max;
    }
    start = end + 1;
  }
  return max;
}

/** Whether `text` nests past the cap, so it must not be lexed or rendered. */
export const tooNested = (text: string): boolean => nestingDepth(text) > MAX_NESTING;
