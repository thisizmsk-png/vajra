// How deeply a Markdown text nests, counted before it is lexed. marked's lexer recurses once per nested blockquote or
// list level, so a file of a few hundred thousand `>` (well under the text cap) can overflow the stack inside it, before
// the renderer's own depth cap applies. Small and pure: the viewer imports it eagerly; the renderer stays a chunk.

/** Nesting past this is shown as source, never lexed. Matches the renderer's own cap (`MAX_DEPTH` in Markdown). */
export const MAX_NESTING = 24;

const FENCE = /^ {0,3}(`{3,}|~{3,})/;
const RULE = /^ {0,3}([*_-])(?:[ \t]*\1){2,}[ \t]*$/;
const space = (c: string | undefined) => c === undefined || /\s/.test(c);

/** The deepest nesting in `text`: blockquote markers plus list levels by indent (every 2 columns before a marker, tabs
 * as 4) at the start of a line, plus the inline spans open at once (emphasis, strikethrough and links). An inline span counts only
 * while it is open: a closing mark pops it, so many bold phrases side by side stay at depth one. Code spans, fenced
 * code and thematic breaks (`***`) are text, not nesting. Inline spans run over a paragraph and reset at a blank line. */
export function nestingDepth(text: string): number {
  let max = 0;
  let fence = "";
  // Open inline spans in this paragraph: the mark that opened each (`[`, `*` or `_`) and how many levels it adds.
  let open: Array<{ mark: string; weight: number }> = [];
  let inline = 0;
  let start = 0;
  while (start <= text.length) {
    let end = text.indexOf("\n", start);
    if (end < 0) end = text.length;
    const line = text.slice(start, end);
    start = end + 1;

    const f = FENCE.exec(line);
    if (fence) {
      if (f && f[1][0] === fence[0] && f[1].length >= fence.length) fence = "";
      continue;
    }
    if (f) { fence = f[1]; continue; }
    if (!line.trim()) { open = []; inline = 0; continue; }

    let i = 0;
    let col = 0;
    let quotes = 0;
    for (; i < line.length; i++) {
      const c = line.charCodeAt(i);
      if (c === 32) col++;
      else if (c === 9) col += 4;
      else if (c === 62) quotes++;
      else break;
    }
    const lead = line[i];
    const block = quotes + ((lead === "-" || lead === "*" || lead === "+" || (lead >= "0" && lead <= "9")) && col > 0 ? Math.floor(col / 2) : 0);

    // Already past the cap on quotes and lists alone: no need to read the line (the file shows as source).
    if (block > MAX_NESTING) return block;
    if (!RULE.test(line.slice(i))) {
      // Backtick run lengths with no closing run further on this line: a later run of the same length cannot close
      // either, so it is not searched for again (many unclosed runs would otherwise rescan the line each time).
      const unclosed = new Set<number>();
      for (let j = i; j < line.length; j++) {
        const c = line[j];
        if (c === "\\") { j++; continue; }
        if (c === "`") {
          // A code span: skip to the closing run of the same length; an unclosed run is literal.
          let k = j;
          while (line[k] === "`") k++;
          const len = k - j;
          const close = unclosed.has(len) ? -1 : line.indexOf(line.slice(j, k), k);
          if (close < 0) unclosed.add(len);
          j = close >= 0 ? close + len - 1 : k - 1;
          continue;
        }
        // Every push is followed by the cap check, so the open stack never holds more than MAX_NESTING + 1 spans and
        // each close's search of it is bounded: the whole count stays linear in the text.
        if (c === "[") {
          open.push({ mark: "[", weight: 1 });
          inline++;
          if (inline + block > MAX_NESTING) return inline + block;
          continue;
        }
        if (c === "]") {
          const at = open.map((o) => o.mark).lastIndexOf("[");
          if (at >= 0) { for (const o of open.splice(at)) inline -= o.weight; }
          continue;
        }
        // Emphasis (`*`, `_`) and strikethrough (`~`, `~~`), each a span that opens and closes.
        if (c === "*" || c === "_" || c === "~") {
          let k = j;
          while (line[k] === c) k++;
          const before = line[j - 1];
          const after = line[k];
          const opens = !space(after);
          const closes = !space(before);
          // `_` inside a word (snake_case) is literal, as in CommonMark.
          const literal = c === "_" && opens && closes;
          if (!literal) {
            const at = closes ? open.map((o) => o.mark).lastIndexOf(c) : -1;
            if (at >= 0) {
              for (const o of open.splice(at)) inline -= o.weight;
            } else if (opens) {
              // `**` is two levels (strong is em inside em in the lexer); a strikethrough run is one.
              const weight = c === "~" ? 1 : Math.min(2, k - j);
              open.push({ mark: c, weight });
              inline += weight;
              if (inline + block > MAX_NESTING) return inline + block;
            }
          }
          if (inline + block > max) max = inline + block;
          j = k - 1;
          continue;
        }
        if (inline + block > max) max = inline + block;
      }
    }
    if (block + inline > max) max = block + inline;
    if (max > MAX_NESTING) return max;
  }
  return max;
}

/** Whether `text` nests past the cap, so it must not be lexed or rendered. */
export const tooNested = (text: string): boolean => nestingDepth(text) > MAX_NESTING;
