// Readable summaries of package manifests (package.json, Cargo.toml) and other small helpers for the viewer. Plain data
// in, plain data out: nothing here runs or evaluates file content.
import { S } from "../../strings";

export type Summary = { fields: Array<[string, string]>; groups: Array<{ title: string; items: Array<[string, string]> }> };

const base = (path: string) => path.slice(path.lastIndexOf("/") + 1);

/** Whether a file has a summary view. */
export const hasSummary = (path: string) => ["package.json", "cargo.toml"].includes(base(path).toLowerCase());

const str = (v: unknown) => (typeof v === "string" ? v : typeof v === "number" || typeof v === "boolean" ? String(v) : "");
const pairs = (v: unknown): Array<[string, string]> =>
  v && typeof v === "object" && !Array.isArray(v) ? Object.entries(v as Record<string, unknown>).map(([k, x]) => [k, str(x) || JSON.stringify(x)]) : [];

function packageJson(text: string): Summary | null {
  let j: unknown;
  try {
    j = JSON.parse(text);
  } catch {
    return null;
  }
  if (!j || typeof j !== "object" || Array.isArray(j)) return null;
  const o = j as Record<string, unknown>;
  const m = S.files.manifest;
  return {
    fields: ([[m.name, str(o.name)], [m.version, str(o.version)], [m.description, str(o.description)]] as Array<[string, string]>).filter(([, v]) => v),
    groups: [
      { title: m.scripts, items: pairs(o.scripts) },
      { title: m.deps, items: pairs(o.dependencies) },
      { title: m.devDeps, items: pairs(o.devDependencies) },
    ],
  };
}

/** The value of a simple TOML right-hand side: a string, or an inline table's `version`, else the raw text. */
function tomlValue(raw: string): string {
  const v = raw.trim();
  const quoted = /^"((?:[^"\\]|\\.)*)"|^'([^']*)'/.exec(v);
  if (quoted) return quoted[1] ?? quoted[2];
  if (v.startsWith("{")) {
    const ver = /\bversion\s*=\s*"([^"]*)"/.exec(v);
    if (ver) return ver[1];
    const path = /\bpath\s*=\s*"([^"]*)"/.exec(v);
    if (path) return path[1];
    const ws = /\bworkspace\s*=\s*true/.exec(v);
    if (ws) return "workspace";
  }
  return v.replace(/\s+#.*$/, "");
}

/** Enough of TOML for a summary: `[section]` headers and `key = value` lines. Multi-line values are skipped. */
function cargoToml(text: string): Summary | null {
  const sections = new Map<string, Array<[string, string]>>();
  let cur = "";
  for (const line of text.split("\n")) {
    const l = line.trim();
    if (!l || l.startsWith("#")) continue;
    const head = /^\[\s*([^\]]+?)\s*\]$/.exec(l);
    if (head) {
      cur = head[1];
      continue;
    }
    const kv = /^([A-Za-z0-9_.\-"]+)\s*=\s*(.+)$/.exec(l);
    if (!kv) continue;
    const list = sections.get(cur) ?? [];
    list.push([kv[1].replace(/"/g, ""), tomlValue(kv[2])]);
    sections.set(cur, list);
  }
  const pkg = sections.get("package");
  if (!pkg && !sections.has("dependencies") && !sections.has("workspace")) return null;
  const get = (k: string) => pkg?.find(([n]) => n === k)?.[1] ?? "";
  const m = S.files.manifest;
  return {
    fields: ([[m.name, get("name")], [m.version, get("version")], [m.edition, get("edition")], [m.description, get("description")]] as Array<[string, string]>).filter(([, v]) => v),
    groups: [
      { title: m.deps, items: sections.get("dependencies") ?? [] },
      { title: m.devDeps, items: sections.get("dev-dependencies") ?? [] },
    ],
  };
}

/** A summary of a manifest, or `null` when the file is not one or cannot be read as one. */
export function summarize(path: string, text: string): Summary | null {
  const name = base(path).toLowerCase();
  if (name === "package.json") return packageJson(text);
  if (name === "cargo.toml") return cargoToml(text);
  return null;
}

/** JSON indented by two spaces, or `null` when it does not parse. */
export function prettyJson(text: string): string | null {
  try {
    return JSON.stringify(JSON.parse(text), null, 2);
  } catch {
    return null;
  }
}

/** 1536 -> "1.5 KB". Decimal-free under 10 of a unit is kept to one place, as the rest of the app shows sizes. */
export function formatSize(n: number): string {
  if (n < 1024) return `${n} B`;
  const units = ["KB", "MB", "GB"];
  let v = n / 1024;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return `${v < 10 ? v.toFixed(1).replace(/\.0$/, "") : Math.round(v)} ${units[i]}`;
}

/** Decode the core's base64 into bytes (images and SVG source). */
export function fromBase64(b64: string): Uint8Array<ArrayBuffer> {
  const s = atob(b64);
  const out = new Uint8Array(new ArrayBuffer(s.length));
  for (let i = 0; i < s.length; i++) out[i] = s.charCodeAt(i);
  return out;
}
