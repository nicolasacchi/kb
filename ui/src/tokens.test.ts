import { describe, expect, it } from "vitest";

// ui/src/tokens.css is the ONE home of the type ramp, spacing steps, radii,
// the z-ladder and motion. Each app imports it from its own tokens.css and
// must not redeclare what it provides.
//
// The files are read with Node's fs, reached through `process.getBuiltinModule`
// (Node >= 22.3, which both apps' engines require) typed as `any`, so the test
// needs no Node typings under `tsc -b`. `import.meta.glob(..., "?raw")` is not
// usable here: vitest's CSS handling returns "" for CSS files, which made every
// map empty. It runs under both apps' vitest (React 18 and 19 alike -- it
// touches neither).
// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as {
  readFileSync(url: URL, enc: "utf8"): string;
};

function text(rel: string): string {
  const t = fs.readFileSync(new URL(rel, import.meta.url), "utf8");
  if (!t.includes("--")) throw new Error(`tokens.test: ${rel} read back empty`);
  return t;
}

/** `selector|--prop` -> normalised value, for every custom property declared
 * at any brace depth (so @media-nested blocks count). Comments stripped. */
function declarations(css: string): Map<string, string> {
  const src = css.replace(/\/\*[\s\S]*?\*\//g, "");
  const out = new Map<string, string>();
  const stack: string[] = [];
  let buf = "";
  for (const ch of src) {
    if (ch === "{") {
      stack.push(buf.replace(/\s+/g, " ").trim());
      buf = "";
    } else if (ch === "}") {
      stack.pop();
      buf = "";
    } else if (ch === ";") {
      const m = buf.match(/^\s*(--[\w-]+)\s*:([\s\S]*)$/);
      if (m && stack.length) out.set(`${stack.join(" > ")}|${m[1]}`, m[2].replace(/\s+/g, " ").trim());
      buf = "";
    } else buf += ch;
  }
  return out;
}

const ui = declarations(text("./tokens.css"));
const props = (m: Map<string, string>) => new Set([...m.keys()].map((k) => k.split("|")[1]));
const web = declarations(text("../../web/src/styles/tokens.css"));
const code = declarations(text("../../web-code/src/styles/tokens.css"));

describe("ui/src/tokens.css", () => {
  it("pins the Margin ramp, the card-scale xl step and the compact floors", () => {
    const v = (sel: string, p: string) => ui.get(`${sel}|${p}`);
    const base = ":root";
    expect(["xs", "sm", "md", "lg", "xl", "title", "hero", "body"].map((s) => v(base, `--fs-${s}`))).toEqual([
      "12px", "13px", "14px", "15px", "17px", "20px", "28px", "15px",
    ]);
    const compact = ':root[data-density="compact"]';
    expect(["sm", "md", "lg", "xl", "title", "hero", "body"].map((s) => v(compact, `--fs-${s}`))).toEqual([
      "12px", "13px", "14px", "16px", "18px", "24px", "14px",
    ]);
    // floors: caption never below 12, body never below 14
    expect(v(compact, "--fs-body")).toBe("14px");
    expect(v(base, "--fs-xs")).toBe("12px");
    expect(v(compact, "--fs-xs")).toBeUndefined();
  });

  it("pins --fs-input at 16px, declared once, and not lowered by compact density", () => {
    expect(ui.get(":root|--fs-input")).toBe("16px");
    expect(ui.get(':root[data-density="compact"]|--fs-input')).toBeUndefined();
    const declared = [...ui.keys()].filter((k) => k.endsWith("|--fs-input"));
    expect(declared).toEqual([":root|--fs-input"]);
    // not redeclared by either app (the existing no-duplicates cases cover the rest of the file)
    expect([web, code].some((m) => props(m).has("--fs-input"))).toBe(false);
    // and not part of the ramp: no other --fs-* declares 16px at :root
    const ramp16 = [...ui].filter(([k, v]) => k.startsWith(":root|--fs-") && v === "16px").map(([k]) => k);
    expect(ramp16).toEqual([":root|--fs-input"]);
  });

  it("pins the DK-U0a desktop tokens, declared once at :root and by neither app", () => {
    const want: [string, string][] = [
      ["--ctl-h", "28px"],
      ["--page-w-narrow", "760px"],
      ["--page-w", "1100px"],
      ["--page-w-wide", "1440px"],
      ["--notices-h", "0px"],
    ];
    for (const [p, v] of want) {
      expect(ui.get(`:root|${p}`), p).toBe(v);
      expect([...ui.keys()].filter((k) => k.endsWith(`|${p}`)), p).toEqual([`:root|${p}`]);
      expect(props(web).has(p) || props(code).has(p), p).toBe(false);
    }
  });

  it("pins spacing, radius, z-ladder and motion", () => {
    const g = (p: string) => ui.get(`:root|${p}`);
    expect([1, 2, 3, 4].map((n) => g(`--pad-${n}`))).toEqual(["4px", "8px", "16px", "24px"]);
    expect(["sm", "md", "lg", "pill"].map((s) => g(`--radius-${s}`))).toEqual(["4px", "8px", "14px", "999px"]);
    expect(["bar", "popover", "popover-hi", "float", "scrim", "drawer", "hint", "modal", "top"].map((s) => g(`--z-${s}`))).toEqual(
      ["5", "20", "30", "35", "40", "41", "50", "100", "1000"],
    );
    expect([g("--pad-2h"), g("--touch-min")]).toEqual(["12px", "44px"]);
    expect([g("--dur-fast"), g("--dur-base")]).toEqual(["100ms", "160ms"]);
  });

  it("is declared nowhere else in web-code", () => {
    const dup = [...props(ui)].filter((p) => props(code).has(p));
    expect(dup).toEqual([]);
  });

  it("is declared nowhere else in web, except the density-scaled --pad-* steps", () => {
    // kb multiplies the spacing steps by --density; that is deliberate and is
    // not unified here. Everything else must come from ui/.
    const allowed = new Set(["--pad-1", "--pad-2", "--pad-2h", "--pad-3", "--pad-4"]);
    const dup = [...props(ui)].filter((p) => props(web).has(p) && !allowed.has(p));
    expect(dup).toEqual([]);
  });

  it("never gives the same selector+property two different values across files", () => {
    for (const other of [web, code]) {
      for (const [k, val] of ui) {
        const p = k.split("|")[1];
        if (other.has(k) && !["--pad-1", "--pad-2", "--pad-2h", "--pad-3", "--pad-4"].includes(p)) expect(other.get(k)).toBe(val);
      }
    }
  });
});
