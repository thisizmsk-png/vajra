// Rendered Markdown for the viewer, loaded only when a Markdown file is shown. Safe by construction: `marked` only
// lexes; this file turns its tokens into React elements, so file text is always a text node and never parsed as HTML.
//  - Raw HTML (a block or an inline tag) is shown as its literal source text, never as markup: no scripts, no styles,
//    no iframes, no event handlers.
//  - Images: only a raster file in this project is shown (read through the core like any other file, then painted on a
//    canvas: no image URL is ever loaded). A remote image is never fetched; a note with its alt text stands in its place.
//  - Links: an http(s) link asks first, showing the whole address, and only then opens in the browser (the core also
//    refuses anything else). A relative link opens that file in the panel. Every other scheme is shown as plain text.
import { lexer } from "marked";
import type { Token, Tokens } from "marked";
import { useEffect, useState } from "react";
import type { ReactNode } from "react";
import { filesApi } from "./api";
import { Bitmap } from "./Bitmap";
import { S } from "../../strings";

export type MdContext = {
  projectId: string;
  worktree: string | null;
  /** The Markdown file's own path, so relative links and images resolve against its folder. */
  path: string;
  onOpenFile: (path: string) => void;
  /** A web link was chosen; `text` is what the link showed, so the confirm step can flag text naming another site. */
  onWebLink: (url: string, text: string) => void;
  /** How deep in nested blocks and inline marks this is; past `MAX_DEPTH` the rest is cut with a note. */
  depth?: number;
};

/** Deepest nesting rendered (lists, quotes, emphasis inside emphasis): a hostile file of thousands of nested `>` or
 * `*` would otherwise build a tree deep enough to stall or overflow the renderer. Real documents stay far below it. */
export const MAX_DEPTH = 24;

const deeper = (ctx: MdContext): MdContext => ({ ...ctx, depth: (ctx.depth ?? 0) + 1 });

/** The plain text a run of inline tokens shows. */
function plainText(tokens: Token[] | undefined): string {
  return (tokens ?? []).map((t) => ("tokens" in t && Array.isArray(t.tokens) && t.tokens.length ? plainText(t.tokens) : "text" in t && typeof t.text === "string" ? t.text : "")).join("");
}


/** `a/b/c.md` + `../d.png` -> `a/d.png`; `null` when it climbs out of the project or is absolute. */
export function resolveRelative(from: string, href: string): string | null {
  const clean = href.split("#")[0].split("?")[0];
  if (!clean || clean.startsWith("/")) return null;
  let decoded: string;
  try {
    decoded = decodeURIComponent(clean);
  } catch {
    return null;
  }
  const parts = from.split("/").slice(0, -1);
  for (const seg of decoded.split("/")) {
    if (seg === "" || seg === ".") continue;
    if (seg === "..") {
      if (!parts.length) return null;
      parts.pop();
    } else parts.push(seg);
  }
  return parts.length ? parts.join("/") : null;
}

export type LinkKind = { kind: "web"; url: string } | { kind: "file"; path: string } | { kind: "anchor" } | { kind: "none" };

/** What a link may do. Anything with a scheme other than http(s) is `none`: shown as text, never followed. */
export function classifyLink(from: string, href: string): LinkKind {
  const h = href.trim();
  if (h.startsWith("#")) return { kind: "anchor" };
  if (/^https?:\/\//i.test(h)) {
    try {
      const u = new URL(h);
      if ((u.protocol === "http:" || u.protocol === "https:") && u.hostname && !u.username && !u.password) return { kind: "web", url: u.href };
    } catch {
      /* not a URL */
    }
    return { kind: "none" };
  }
  // A scheme (`javascript:`, `file:`, `data:`, `vscode:`...) or a protocol-relative `//host`.
  if (/^[a-z][a-z0-9+.-]*:/i.test(h) || h.startsWith("//")) return { kind: "none" };
  const path = resolveRelative(from, h);
  return path ? { kind: "file", path } : { kind: "none" };
}

const NAMED: Record<string, string> = { amp: "&", lt: "<", gt: ">", quot: '"', apos: "'", nbsp: " ", copy: "©", reg: "®", mdash: "—", ndash: "–", hellip: "…", rarr: "→", larr: "←" };

/** Decode the HTML entities marked leaves in text. The result is shown as a text node, so it can't become markup. */
export function decodeEntities(s: string): string {
  return s.replace(/&(#x[0-9a-f]{1,6}|#[0-9]{1,7}|[a-z]{2,8});/gi, (m, e: string) => {
    if (e[0] === "#") {
      const n = e[1] === "x" || e[1] === "X" ? parseInt(e.slice(2), 16) : parseInt(e.slice(1), 10);
      return n > 0 && n <= 0x10ffff && !(n >= 0xd800 && n <= 0xdfff) ? String.fromCodePoint(n) : m;
    }
    return NAMED[e.toLowerCase()] ?? m;
  });
}

function LocalImage({ ctx, path, alt }: { ctx: MdContext; path: string; alt: string }) {
  const [img, setImg] = useState<{ base64: string; mime: string } | null>(null);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    let live = true;
    filesApi.read(ctx.projectId, ctx.worktree, path).then(
      (r) => {
        if (!live) return;
        // SVG is never drawn from a Markdown page either (see the viewer), only raster images.
        if (r.kind !== "image" || r.mime === "image/svg+xml") return setFailed(true);
        setImg({ base64: r.base64, mime: r.mime });
      },
      () => live && setFailed(true),
    );
    return () => { live = false; };
  }, [ctx.projectId, ctx.worktree, path]);
  if (failed) return <span className="v-md__note">{alt ? `${S.files.imageFailed} ${alt}` : S.files.imageFailed}</span>;
  return img ? <Bitmap base64={img.base64} mime={img.mime} alt={alt} className="v-md__img" onFail={() => setFailed(true)} /> : <span className="v-md__note">{alt}</span>;
}

function inline(tokens: Token[] | undefined, outer: MdContext, key = ""): ReactNode[] {
  // Too deep: the rest of this run as plain text, which cannot nest further.
  if ((outer.depth ?? 0) >= MAX_DEPTH) return [plainText(tokens)];
  const ctx = deeper(outer);
  return (tokens ?? []).map((t, i) => {
    const k = `${key}${i}`;
    switch (t.type) {
      case "text":
      case "escape": {
        const x = t as Tokens.Text;
        return x.tokens?.length ? <span key={k}>{inline(x.tokens, ctx, k)}</span> : decodeEntities(x.text);
      }
      case "strong":
        return <strong key={k}>{inline((t as Tokens.Strong).tokens, ctx, k)}</strong>;
      case "em":
        return <em key={k}>{inline((t as Tokens.Em).tokens, ctx, k)}</em>;
      case "del":
        return <del key={k}>{inline((t as Tokens.Del).tokens, ctx, k)}</del>;
      case "codespan":
        return <code key={k} className="v-md__code">{decodeEntities((t as Tokens.Codespan).text)}</code>;
      case "br":
        return <br key={k} />;
      case "link": {
        const l = t as Tokens.Link;
        const target = classifyLink(ctx.path, l.href);
        const label = inline(l.tokens, ctx, k);
        if (target.kind === "web")
          return <button key={k} type="button" className="v-md__link" title={target.url} onClick={() => ctx.onWebLink(target.url, plainText(l.tokens))}>{label}</button>;
        if (target.kind === "file")
          return <button key={k} type="button" className="v-md__link" title={target.path} onClick={() => ctx.onOpenFile(target.path)}>{label}</button>;
        return <span key={k} title={target.kind === "none" ? S.files.md.notLink : undefined}>{label}</span>;
      }
      case "image": {
        const im = t as Tokens.Image;
        const alt = decodeEntities(im.text);
        const target = classifyLink(ctx.path, im.href);
        if (target.kind === "file") return <LocalImage key={k} ctx={ctx} path={target.path} alt={alt} />;
        return <span key={k} className="v-md__note">{S.files.md.remoteImage(alt)}</span>;
      }
      case "html":
        // Raw inline HTML is shown as what it is: text.
        return <code key={k} className="v-md__code">{(t as Tokens.HTML).text}</code>;
      default:
        return "raw" in t && typeof t.raw === "string" ? t.raw : null;
    }
  });
}

function block(t: Token, ctx: MdContext, k: string): ReactNode {
  switch (t.type) {
    case "heading": {
      const h = t as Tokens.Heading;
      const Tag = `h${Math.min(6, Math.max(1, h.depth))}` as "h1";
      return <Tag key={k} className={`v-md__h v-md__h${h.depth}`}>{inline(h.tokens, ctx, k)}</Tag>;
    }
    case "paragraph":
      return <p key={k}>{inline((t as Tokens.Paragraph).tokens, ctx, k)}</p>;
    case "text": {
      const x = t as Tokens.Text;
      return <span key={k}>{x.tokens ? inline(x.tokens, ctx, k) : decodeEntities(x.text)}</span>;
    }
    case "code":
      return <pre key={k} className="v-md__pre"><code>{(t as Tokens.Code).text}</code></pre>;
    case "blockquote":
      return <blockquote key={k} className="v-md__quote">{blocks((t as Tokens.Blockquote).tokens, ctx, k)}</blockquote>;
    case "hr":
      return <hr key={k} className="v-md__hr" />;
    case "list": {
      const l = t as Tokens.List;
      const items = l.items.map((it, i) => (
        <li key={i}>
          {it.task && <input type="checkbox" checked={!!it.checked} disabled aria-label={it.checked ? S.files.md.taskDone : S.files.md.taskOpen} />}
          {blocks(it.tokens.filter((x) => x.type !== "checkbox"), ctx, `${k}-${i}`)}
        </li>
      ));
      return l.ordered ? <ol key={k} start={typeof l.start === "number" ? l.start : undefined}>{items}</ol> : <ul key={k}>{items}</ul>;
    }
    case "table": {
      const tb = t as Tokens.Table;
      const align = (a: string | null) => (a ? { textAlign: a as "left" } : undefined);
      return (
        <div key={k} className="v-md__table">
          <table>
            <thead><tr>{tb.header.map((c, i) => <th key={i} style={align(tb.align[i])}>{inline(c.tokens, ctx, `${k}h${i}`)}</th>)}</tr></thead>
            <tbody>{tb.rows.map((r, ri) => <tr key={ri}>{r.map((c, i) => <td key={i} style={align(tb.align[i])}>{inline(c.tokens, ctx, `${k}r${ri}c${i}`)}</td>)}</tr>)}</tbody>
          </table>
        </div>
      );
    }
    case "html":
      // Raw block HTML: its source, as text.
      return <pre key={k} className="v-md__pre"><code>{(t as Tokens.HTML).text}</code></pre>;
    case "space":
    case "def":
      return null;
    default:
      return "raw" in t && typeof t.raw === "string" ? <p key={k}>{t.raw}</p> : null;
  }
}

function blocks(tokens: Token[], outer: MdContext, key = ""): ReactNode[] {
  if ((outer.depth ?? 0) >= MAX_DEPTH) return [<p key={`${key}-cut`} className="v-md__note">{S.files.md.depthCut}</p>];
  const ctx = deeper(outer);
  return tokens.map((t, i) => block(t, ctx, `${key}-${i}`));
}

export function Markdown({ text, ctx }: { text: string; ctx: MdContext }) {
  const tokens = lexer(text, { gfm: true });
  return <div className="v-md">{blocks(tokens, ctx)}</div>;
}
