import { describe, expect, it } from "vitest";
import { S } from "../strings";

/** Every visible string: plain ones as they are, and each string-building function called with sample arguments. */
function visible(node: unknown, path: string, out: Array<[string, string]>) {
  if (typeof node === "string") out.push([path, node]);
  else if (typeof node === "function") {
    try {
      const made = (node as (...a: unknown[]) => unknown)(2, 3, 4, 5);
      if (typeof made === "string") out.push([path, made]);
    } catch { /* a builder that needs richer arguments is covered by its own screen's tests */ }
  } else if (node && typeof node === "object") {
    for (const [k, v] of Object.entries(node)) visible(v, path ? `${path}.${k}` : k, out);
  }
}

describe("wording", () => {
  it("uses run and workers in general UI copy", () => {
    // Engine install checks open campaigns separately from runs, so this refusal must name both.
    const campaignBlocker = new Set(["setup.runReason.engine_in_use", "setup.engineManual.engine_in_use"]);
    const all: Array<[string, string]> = [];
    visible(S, "", all);
    expect(all.length).toBeGreaterThan(300);
    expect(all.filter(([path, text]) => /\bcrews?\b/i.test(text) || (!campaignBlocker.has(path) && /\bcampaigns?\b/i.test(text))).map(([path, text]) => `${path}: ${text}`)).toEqual([]);
  });
});
