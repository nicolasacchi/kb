// BPH-S3 — the phone contract of "Pause to free memory", pinned as source (jsdom has no layout; the measured
// 44 px pins live in tests/e2e/spa-terminals-pause.spec.ts). Node environment on purpose.

import { describe, expect, it } from "vitest";

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as { readFileSync(path: string, enc: "utf8"): string };
const read = (rel: string): string => fs.readFileSync(decodeURIComponent(new URL(rel, import.meta.url).pathname), "utf8");
const css = read("./pause.css");

/** Every `selector { ... }` pair inside the (single) media block. */
function rules(): Array<{ sel: string; body: string }> {
  const stripped = css.replace(/\/\*[\s\S]*?\*\//g, "");
  const out: Array<{ sel: string; body: string }> = [];
  const re = /([^{}@]+)\{([^{}]*)\}/g;
  let m: RegExpExecArray | null;
  while ((m = re.exec(stripped)) !== null) out.push({ sel: m[1].trim(), body: m[2] });
  return out;
}

describe("phone pause stylesheet", () => {
  it("every selector starts with :root:root (the cascade-trap rule)", () => {
    const all = rules();
    expect(all.length).toBeGreaterThan(10);
    for (const r of all) for (const s of r.sel.split(",")) expect(s.trim().startsWith(":root:root ")).toBe(true);
  });
  it("sits in the phone media block", () => {
    expect(css).toContain("@media (max-width: 860px)");
  });
  it("Resume, Keep, the strip button, the group header and the settings controls are 44 px", () => {
    const body = (sel: string): string =>
      rules()
        .filter((r) => r.sel.split(",").map((s) => s.trim()).includes(`:root:root ${sel}`))
        .map((r) => r.body)
        .join(";");
    for (const sel of [".kb-pause__resume", ".kb-pause__keep", ".kb-pause__btn", ".kb-pause__stripbtn", ".kb-pausecard__primary", ".kb-pausecard__btn"]) {
      expect(body(sel)).toMatch(/min-height:\s*var\(--touch-min\)/);
    }
    expect(body(".kb-pause__group > summary")).toMatch(/min-height:\s*var\(--touch-min\)/);
    expect(body(".kb-pauseset select")).toMatch(/min-height:\s*var\(--touch-min\)/);
  });
  it("Resume on the card is sticky, and no pixel tap size is hard-coded", () => {
    expect(css).toMatch(/\.kb-pausecard__primary\s*\{[^}]*position:\s*sticky/);
    expect(css).not.toMatch(/min-(height|width):\s*(3\d|4[0-3])px/);
  });
});
