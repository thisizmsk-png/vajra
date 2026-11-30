// Syntax highlighting for the viewer, loaded only when a code file is shown: the highlighter core is its own chunk and
// each language is another, fetched the first time a file of that kind opens. Output is plain data (text runs with a
// token kind), never HTML, so nothing from a file is ever parsed as markup.
import type { LanguageFn } from "highlight.js";

/** A run of text with the highlighter's token kinds (`keyword`, `string`, ...), outermost first. */
export type Run = { text: string; kinds: string[] };
export type Line = Run[];

const LANGS: Record<string, () => Promise<{ default: LanguageFn }>> = {
  bash: () => import("highlight.js/lib/languages/bash"),
  c: () => import("highlight.js/lib/languages/c"),
  cpp: () => import("highlight.js/lib/languages/cpp"),
  csharp: () => import("highlight.js/lib/languages/csharp"),
  css: () => import("highlight.js/lib/languages/css"),
  diff: () => import("highlight.js/lib/languages/diff"),
  dockerfile: () => import("highlight.js/lib/languages/dockerfile"),
  go: () => import("highlight.js/lib/languages/go"),
  ini: () => import("highlight.js/lib/languages/ini"),
  java: () => import("highlight.js/lib/languages/java"),
  javascript: () => import("highlight.js/lib/languages/javascript"),
  json: () => import("highlight.js/lib/languages/json"),
  kotlin: () => import("highlight.js/lib/languages/kotlin"),
  makefile: () => import("highlight.js/lib/languages/makefile"),
  markdown: () => import("highlight.js/lib/languages/markdown"),
  php: () => import("highlight.js/lib/languages/php"),
  python: () => import("highlight.js/lib/languages/python"),
  ruby: () => import("highlight.js/lib/languages/ruby"),
  rust: () => import("highlight.js/lib/languages/rust"),
  scss: () => import("highlight.js/lib/languages/scss"),
  sql: () => import("highlight.js/lib/languages/sql"),
  swift: () => import("highlight.js/lib/languages/swift"),
  typescript: () => import("highlight.js/lib/languages/typescript"),
  xml: () => import("highlight.js/lib/languages/xml"),
  yaml: () => import("highlight.js/lib/languages/yaml"),
};

const BY_EXT: Record<string, string> = {
  sh: "bash", bash: "bash", zsh: "bash", c: "c", h: "c", cc: "cpp", cpp: "cpp", hpp: "cpp", cs: "csharp", css: "css",
  diff: "diff", patch: "diff", go: "go", ini: "ini", toml: "ini", cfg: "ini", conf: "ini", java: "java", js: "javascript",
  mjs: "javascript", cjs: "javascript", jsx: "javascript", json: "json", jsonc: "json", kt: "kotlin", kts: "kotlin",
  md: "markdown", markdown: "markdown", php: "php", py: "python", rb: "ruby", rs: "rust", scss: "scss", sql: "sql",
  swift: "swift", ts: "typescript", tsx: "typescript", mts: "typescript", cts: "typescript", html: "xml", htm: "xml",
  xml: "xml", svg: "xml", plist: "xml", yml: "yaml", yaml: "yaml",
};
const BY_NAME: Record<string, string> = { dockerfile: "dockerfile", makefile: "makefile", gnumakefile: "makefile", "cargo.lock": "ini" };

/** The highlighter language for a path, or `null` for plain text. */
export function languageFor(path: string): string | null {
  const name = path.slice(path.lastIndexOf("/") + 1).toLowerCase();
  if (BY_NAME[name]) return BY_NAME[name];
  const dot = name.lastIndexOf(".");
  return dot > 0 ? (BY_EXT[name.slice(dot + 1)] ?? null) : null;
}

/** Highlighting stops past this size: a 1 MiB file still opens at once, as plain text. */
export const HIGHLIGHT_MAX = 300_000;

/** Split text into lines of one plain run each (no trailing empty line for a final newline). */
export function plainLines(text: string): Line[] {
  const parts = text.split("\n");
  if (parts.length > 1 && parts[parts.length - 1] === "") parts.pop();
  return parts.map((t) => [{ text: t, kinds: [] }]);
}

type Hast = { type: string; value?: string; properties?: { className?: unknown }; children?: Hast[] };

/** Flatten the highlighter's tree into lines, carrying each run's token kinds across line breaks. */
export function hastToLines(root: Hast): Line[] {
  const lines: Line[] = [[]];
  const walk = (n: Hast, kinds: string[]) => {
    if (n.type === "text") {
      const parts = (n.value ?? "").split("\n");
      parts.forEach((p, i) => {
        if (i > 0) lines.push([]);
        if (p) lines[lines.length - 1].push({ text: p, kinds });
      });
      return;
    }
    const cls = n.properties?.className;
    const own = Array.isArray(cls) ? cls.filter((c): c is string => typeof c === "string").map((c) => c.replace(/^hljs-/, "")) : [];
    for (const c of n.children ?? []) walk(c, own.length ? [...kinds, ...own] : kinds);
  };
  walk(root, []);
  if (lines.length > 1 && lines[lines.length - 1].length === 0) lines.pop();
  return lines;
}

type Low = ReturnType<(typeof import("lowlight"))["createLowlight"]>;
let core: Promise<Low> | null = null;
const registered = new Set<string>();

/** Highlight `text` as `lang`; plain lines for no language, a file past `HIGHLIGHT_MAX`, or any failure. */
export async function highlight(text: string, lang: string | null): Promise<Line[]> {
  if (!lang || !LANGS[lang] || text.length > HIGHLIGHT_MAX) return plainLines(text);
  try {
    // Destructured, so the bundler keeps only createLowlight: the package entry also re-exports every grammar.
    core ??= import("lowlight").then(({ createLowlight }) => createLowlight());
    const low = await core;
    if (!registered.has(lang)) {
      const def = (await LANGS[lang]()).default;
      low.register(lang, def);
      registered.add(lang);
    }
    return hastToLines(low.highlight(lang, text) as unknown as Hast);
  } catch {
    return plainLines(text);
  }
}
