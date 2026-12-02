// Dev server only: `?fixture=files` makes harbor-api a registered project with a small folder for the Files panel,
// one worker copy, three changed files and the refusals the core gives. Screenshots and the click crawl use it.

/** The registered id the core would give harbor-api. */
export const FILES_PROJECT = "p_01JD5Q3W8M4N2K7R9T6V5X3Y2Z";

const README = `# harbor-api

The HTTP API behind Harbor: accounts, API keys and the rate limiter.

## Running it

1. \`npm ci\`
2. \`npm run dev\` starts the server on port 4000.
3. \`npm test\` runs the unit tests; see [the test notes](docs/testing.md).

## Rate limits

Every API key gets a token bucket. The limits live in [rateLimit.ts](src/middleware/rateLimit.ts):

| Plan | Requests per minute | Burst |
| --- | ---: | ---: |
| Free | 60 | 20 |
| Team | 600 | 100 |

> A shared office network is not throttled as one client: limits are per key, not per address.

- [x] Token bucket per key
- [ ] Limits on the API keys page

Raw markup such as <b onclick="alert(1)">this</b> is shown as text. A [script link](javascript:alert(1)) does nothing.
Read more on [the project site](https://example.com/harbor).

![Architecture](https://example.com/arch.png)
`;

const RATE_LIMIT = `import type { Request, Response, NextFunction } from "express";
import { store } from "../store";

/** Requests a key may make per minute, by plan. */
export const LIMITS = { free: 60, team: 600 } as const;
const BURST = { free: 20, team: 100 } as const;

type Bucket = { tokens: number; at: number };

export function rateLimit(plan: keyof typeof LIMITS) {
  const perMs = LIMITS[plan] / 60_000;
  return async (req: Request, res: Response, next: NextFunction) => {
    const key = req.header("x-api-key");
    if (!key) return res.status(401).json({ error: "missing_key" });
    const now = Date.now();
    const b: Bucket = (await store.get(key)) ?? { tokens: BURST[plan], at: now };
    b.tokens = Math.min(BURST[plan], b.tokens + (now - b.at) * perMs);
    b.at = now;
    if (b.tokens < 1) {
      const wait = Math.ceil((1 - b.tokens) / perMs / 1000);
      res.setHeader("Retry-After", String(wait));
      return res.status(429).json({ error: "rate_limited", retry_after: wait });
    }
    b.tokens -= 1;
    await store.set(key, b);
    next();
  };
}
`;

const SERVER = `import express from "express";
import { rateLimit } from "./middleware/rateLimit";
import { keys } from "./routes/keys";

const app = express();
app.use(express.json());
app.use("/v1", rateLimit("free"));
app.use("/v1/keys", keys);

const port = Number(process.env.PORT ?? 4000);
app.listen(port, () => console.log(\`harbor-api on :\${port}\`));
`;

const PACKAGE = JSON.stringify({
  name: "harbor-api", version: "0.14.2", description: "The HTTP API behind Harbor", private: true,
  scripts: { dev: "tsx watch src/server.ts", build: "tsc -p .", test: "vitest run" },
  dependencies: { express: "^5.1.0", ioredis: "^5.4.1" },
  devDependencies: { "@types/express": "^5.0.0", tsx: "^4.19.2", typescript: "^5.7.2", vitest: "^3.0.4" },
});

const CARGO = `[package]
name = "limiter-core"
version = "0.3.0"
edition = "2021"
description = "The token bucket, shared with the edge worker"

[dependencies]
serde = { version = "1", features = ["derive"] }
thiserror = "2"

[dev-dependencies]
proptest = "1.5"
`;

const TSCONFIG = `{"compilerOptions":{"target":"ES2022","module":"NodeNext","strict":true,"outDir":"dist"},"include":["src"]}`;

const TEXT: Record<string, string> = {
  "README.md": README,
  "package.json": PACKAGE,
  "tsconfig.json": TSCONFIG,
  ".gitignore": "node_modules\ndist\n.env\n",
  "src/server.ts": SERVER,
  "src/middleware/rateLimit.ts": RATE_LIMIT,
  "src/store.ts": `import Redis from "ioredis";\n\nexport const store = new Redis(process.env.REDIS_URL);\n`,
  "src/routes/keys.ts": `import { Router } from "express";\n\nexport const keys = Router();\nkeys.get("/", (_req, res) => res.json({ keys: [] }));\n`,
  "test/rateLimit.test.ts": `import { describe, it, expect } from "vitest";\nimport { LIMITS } from "../src/middleware/rateLimit";\n\ndescribe("limits", () => {\n  it("free is 60", () => expect(LIMITS.free).toBe(60));\n});\n`,
  "test/rateLimit.redis.test.ts": `import { it } from "vitest";\n\nit.todo("shares a bucket across two servers");\n`,
  "docs/testing.md": "# Testing\n\nRun `npm test`. Redis tests need `REDIS_URL`.\n",
  "tools/limiter-rs/Cargo.toml": CARGO,
};

type Node = { name: string; path: string; kind: "dir" | "file" | "link" | "other"; link: boolean; size: number | null; ignored: boolean };

const IGNORED_DIRS = ["node_modules", "dist"];
const EXTRA: Node[] = [
  { name: "node_modules", path: "node_modules", kind: "dir", link: false, size: null, ignored: true },
  { name: "dist", path: "dist", kind: "dir", link: false, size: null, ignored: true },
  { name: ".env", path: ".env", kind: "file", link: false, size: 182, ignored: true },
  { name: "logo.bin", path: "docs/logo.bin", kind: "file", link: false, size: 48_211, ignored: false },
  { name: "fixtures.sql", path: "test/fixtures.sql", kind: "file", link: false, size: 3_400_000, ignored: false },
  { name: "shared", path: "shared", kind: "link", link: true, size: null, ignored: false },
];

function list(path: string, showIgnored: boolean) {
  const prefix = path ? `${path}/` : "";
  const seen = new Map<string, Node>();
  for (const p of Object.keys(TEXT)) {
    if (!p.startsWith(prefix)) continue;
    const rest = p.slice(prefix.length);
    const name = rest.split("/")[0];
    const dir = rest.includes("/");
    seen.set(name, { name, path: prefix + name, kind: dir ? "dir" : "file", link: false, size: dir ? null : TEXT[p].length, ignored: false });
  }
  for (const e of EXTRA) {
    if (e.path.slice(0, e.path.lastIndexOf("/") + 1) === prefix) seen.set(e.name, e);
  }
  const entries = [...seen.values()]
    .filter((e) => showIgnored || !e.ignored)
    .sort((a, b) => (a.kind === "dir") === (b.kind === "dir") ? a.name.localeCompare(b.name) : a.kind === "dir" ? -1 : 1);
  return { path, entries, truncated: false, skipped: 0 };
}

const refused = (error: string, detail: string) => ({ error, detail });

/** Answers for the file commands and `project_list`, or `undefined` for anything else. Throws the core's refusals. */
export function filesFixture(cmd: string, args?: Record<string, unknown>): unknown {
  if (cmd === "project_list") {
    return { projects: [{ schema: "vajra.project/1", id: FILES_PROJECT, name: "harbor-api", root: "~/code/harbor-api", created: "2026-11-01T09:00:00Z", archived: null, rev: 1 }], skipped: 0, truncated: false };
  }
  if (!cmd.startsWith("files_")) return undefined;
  const path = String(args?.path ?? "");
  if (cmd === "files_roots") return { project_id: FILES_PROJECT, name: "harbor-api", root: "~/code/harbor-api", worktrees: [{ name: "t2-r1", branch: "vajra/20261106-2140/t2" }] };
  if (cmd === "files_list") {
    if (IGNORED_DIRS.some((d) => path === d || path.startsWith(`${d}/`))) return { path, entries: [], truncated: false, skipped: 0 };
    return list(path, !!args?.showIgnored);
  }
  if (cmd === "files_index") return { paths: Object.keys(TEXT).concat(EXTRA.filter((e) => e.kind === "file" && !e.ignored).map((e) => e.path)).sort(), truncated: false };
  if (cmd === "files_changed") {
    return { base: "4e1c9a2", files: [
      { path: "src/middleware/rateLimit.ts", status: "M", from: null },
      { path: "test/rateLimit.redis.test.ts", status: "A", from: null },
      { path: "src/legacy/throttle.ts", status: "D", from: null },
    ], truncated: false };
  }
  if (cmd === "files_diff") {
    // A deleted file whose earlier content the engine could not check: hidden, with the reason as a code.
    if (path === "src/legacy/throttle.ts") return { path, kind: "deleted", base: "4e1c9a2", base_hidden: true, base_text: null, notice: "unchecked" };
    if (!TEXT[path]) throw refused("not_found", "no such file or folder");
    const rate = path === "src/middleware/rateLimit.ts";
    const added = rate ? [6, 7, 18, 19, 20, 21, 22] : TEXT[path].split("\n").slice(0, -1).map((_, i) => i + 1);
    const removed: Array<[number, number]> = rate ? [[17, 2]] : [];
    // A changed file the engine cleared shows what it held at the base; a new file has no base side.
    const side = rate
      ? { base_hidden: false, base_text: TEXT[path].split("\n").filter((_, i) => ![5, 6, 17, 18, 19, 20, 21].includes(i)).join("\n"), notice: null }
      : { base_hidden: false, base_text: null, notice: null };
    return { path, kind: "text", base: "4e1c9a2", text: TEXT[path], added, removed, untracked: path.startsWith("test/rateLimit.redis"), ...side };
  }
  if (cmd === "files_read") {
    if (path === ".env") throw refused("protected", "the app does not show this file");
    if (path === "docs/logo.bin") return { path, size: 48_211, kind: "binary" };
    if (path === "test/fixtures.sql") return { path, size: 3_400_000, kind: "too_large", cap: 1_048_576 };
    if (path === "shared") throw refused("outside_root", "the path leads outside the project");
    if (!TEXT[path]) throw refused("not_found", "no such file or folder");
    return { path, size: TEXT[path].length, kind: "text", text: TEXT[path] };
  }
  if (cmd === "files_open_link") return { opened: true };
  return undefined;
}
