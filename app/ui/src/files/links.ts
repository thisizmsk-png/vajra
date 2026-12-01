// Checks on a web link before it opens in the browser. Small and pure: the viewer imports it eagerly, while the
// Markdown renderer that finds links stays its own chunk.

/** Endings that make bare text a file name, not a site (`README.md`, `main.rs`): without a scheme or `www.` they are
 * never read as an address. A text with `https://` or `www.` in front is always read as one. */
const FILE_ENDINGS = new Set([
  "md", "mdx", "txt", "rst", "adoc", "ts", "tsx", "js", "jsx", "mjs", "cjs", "json", "jsonc", "rs", "toml", "yml", "yaml",
  "lock", "css", "scss", "less", "html", "htm", "xml", "svg", "png", "jpg", "jpeg", "gif", "webp", "ico", "py", "rb", "go",
  "java", "kt", "swift", "c", "h", "cc", "cpp", "hpp", "cs", "php", "pl", "sh", "bash", "zsh", "ps1", "bat", "sql", "env",
  "ini", "cfg", "conf", "log", "csv", "tsv", "pdf", "zip", "gz", "tar", "wasm", "map", "vue", "svelte", "astro", "lua",
  "dart", "ex", "exs", "erl", "hs", "ml", "r", "jl", "scala", "clj", "gradle", "properties", "dockerfile", "makefile",
]);

/** A host name as the browser would send it (lowercase; another script turned into its `xn--` form), or null. */
function normalHost(h: string): string | null {
  try {
    return new URL(`http://${h}`).hostname;
  } catch {
    return null;
  }
}

/** The host a link's visible text claims, when it reads like an address (`example.com`, `https://example.com/x`, a
 * name in another script), as the browser would write it; null for plain words and bare file names. */
export function claimedHost(text: string): string | null {
  const t = text.trim();
  if (!t || /\s/.test(t)) return null;
  const m = /^(https?:\/\/)?((?:[\p{L}\p{N}-]+\.)+[\p{L}]{2,}|\d{1,3}(?:\.\d{1,3}){3}|localhost)(?::\d+)?(?:[/?#].*)?$/iu.exec(t);
  if (!m) return null;
  const host = m[2];
  const strong = !!m[1] || /^www\./i.test(host);
  if (!strong && FILE_ENDINGS.has(host.slice(host.lastIndexOf(".") + 1).toLowerCase())) return null;
  return normalHost(host);
}

const bare = (h: string) => h.toLowerCase().replace(/^www\./, "");

/** Whether a link's text names a different site than where it goes. */
export function textMismatch(text: string, url: string): boolean {
  const claimed = claimedHost(text);
  if (!claimed) return false;
  try {
    return bare(new URL(url).hostname) !== bare(claimed);
  } catch {
    return true;
  }
}

/** Whether an IPv4 address (as its four numbers) is on this computer or a private or shared network. */
function localV4(a: number, b: number): boolean {
  return a === 127 || a === 10 || a === 0 || (a === 169 && b === 254) || (a === 172 && b >= 16 && b <= 31) || (a === 192 && b === 168)
    || (a === 100 && b >= 64 && b <= 127);
}

/** Whether `url` points at this computer or a private network: opening it can reach a local service. */
export function isLocalAddress(url: string): boolean {
  let h: string;
  try {
    h = new URL(url).hostname.toLowerCase().replace(/^\[|\]$/g, "");
  } catch {
    return false;
  }
  if (h === "localhost" || h.endsWith(".localhost") || h.endsWith(".local") || h === "0.0.0.0") return true;
  if (h === "::1" || h === "::" || /^f[cd][0-9a-f]{2}:/.test(h) || /^fe[89ab][0-9a-f]:/.test(h)) return true;
  // An IPv4 address written as IPv6 (the parser writes the mapped 127.0.0.1 as ::ffff:7f00:1): check the address inside.
  const mapped = /^::ffff:([0-9a-f]{1,4}):[0-9a-f]{1,4}$/.exec(h);
  if (mapped) {
    const hi = parseInt(mapped[1], 16);
    return localV4(hi >> 8, hi & 255);
  }
  const v4 = /^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})$/.exec(h);
  return !!v4 && localV4(Number(v4[1]), Number(v4[2]));
}
