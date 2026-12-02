// Key caps never ask the system UI font for a glyph it lacks. One missing glyph (it was Return, U+21B5, on the
// first-run screen's key hint) makes WebKit load its whole fallback font list, about 25 fonts and several MB, into the
// page's process, and the idle memory gate counts it. Keys the UI font has no glyph for are drawn as icons instead.
import { readFileSync, readdirSync, statSync } from "node:fs";
import { join, resolve } from "node:path";
import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { Kbd } from "../components/ui/base";

afterEach(cleanup);

/** Characters the system UI font (SF) draws itself. Measured: these load no fallback font. */
const SAFE = /^[\x20-\x7e⌘⇧⌥⌃↑↓←→⌫⇥·…]*$/u;

describe("key caps", () => {
  it("draw Return as an icon, not a text glyph, and keep its spoken name", () => {
    const { container } = render(<Kbd keys={["⌘", "↵"]} />);
    const cap = container.querySelector(".v-kbd")!;
    expect(cap.textContent).toBe("⌘");
    expect(cap.querySelector("svg.v-kbd__icon")).toBeTruthy();
    expect(container.querySelector(".v-kbd-group")?.getAttribute("aria-label")).toBe("Command Return");
  });

  it("a bare Return cap holds no text at all", () => {
    const { container } = render(<Kbd keys={["↵"]} decorative />);
    expect(container.querySelector(".v-kbd")!.textContent).toBe("");
    expect(container.querySelector(".v-kbd svg")).toBeTruthy();
  });

  it("every key the shipped UI passes to a key cap renders only glyphs the UI font has", () => {
    // Every `keys={[...]}` and `keys: [...]` literal in the app's source, rendered the way a cap renders it.
    const roots = [resolve(__dirname, "../src"), resolve(__dirname, "../components")];
    const files: string[] = [];
    const walk = (d: string) => readdirSync(d).forEach((n) => { const p = join(d, n); if (statSync(p).isDirectory()) walk(p); else if (/\.tsx?$/.test(n)) files.push(p); });
    roots.forEach(walk);
    const chords: string[][] = [];
    for (const f of files) {
      for (const m of readFileSync(f, "utf8").matchAll(/keys(?:=\{|:\s*)\[([^\]]*)\]/g)) {
        const keys = [...m[1].matchAll(/"([^"]*)"/g)].map((k) => k[1]);
        if (keys.length) chords.push(keys);
      }
    }
    expect(chords.length).toBeGreaterThan(10);
    const bad = chords.filter((keys) => {
      const { container } = render(<Kbd keys={keys} decorative />);
      const text = container.querySelector(".v-kbd")!.textContent ?? "";
      cleanup();
      return !SAFE.test(text);
    });
    expect(bad).toEqual([]);
  });
});
