// Checks on a web link before it opens in the browser. Small and pure: the viewer imports it eagerly, while the
// Markdown renderer that finds links stays its own chunk.

/** The host a link's visible text claims, when it reads like an address (`example.com`, `https://example.com/x`). */
export function claimedHost(text: string): string | null {
  const t = text.trim();
  if (!t || /\s/.test(t)) return null;
  const m = /^(?:https?:\/\/)?((?:[a-z0-9-]+\.)+[a-z]{2,}|\d{1,3}(?:\.\d{1,3}){3}|localhost)(?::\d+)?(?:[/?#].*)?$/i.exec(t);
  return m ? m[1].toLowerCase() : null;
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
  const v4 = /^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})$/.exec(h);
  if (!v4) return false;
  const [a, b] = [Number(v4[1]), Number(v4[2])];
  return a === 127 || a === 10 || a === 0 || (a === 169 && b === 254) || (a === 172 && b >= 16 && b <= 31) || (a === 192 && b === 168);
}
