// GSPA1 - source pins for components/guests: text a guest wrote is never given to an HTML or Markdown sink, and a
// guest-written string is never placed in an attribute. (The terminal conversation view has the same scoped test.)
import { describe, expect, it } from "vitest";

const sources = import.meta.glob("./*.{ts,tsx}", { query: "?raw", import: "default", eager: true }) as Record<string, string>;
const names = Object.keys(sources).filter((n) => !/\.test\./.test(n));

describe("components/guests source", () => {
  it("finds the components it is meant to guard", () => {
    expect(names.length).toBeGreaterThanOrEqual(6);
    expect(names).toContain("./GuestText.tsx");
    expect(names).toContain("./Activity.tsx");
  });

  it("has no inner-HTML sink, no Markdown renderer and no raw-HTML plugin", () => {
    for (const n of names) {
      expect(sources[n].includes("dangerouslySetInnerHTML"), n).toBe(false);
      expect(sources[n].includes("innerHTML"), n).toBe(false);
      expect(sources[n].includes("react-markdown"), n).toBe(false);
      expect(sources[n].includes("rehype-raw"), n).toBe(false);
    }
  });

  it("never puts a query in a title or an aria-label, and never copies one", () => {
    const activity = sources["./Activity.tsx"];
    expect(activity).not.toMatch(/\btitle=/);
    expect(activity).not.toMatch(/aria-label=\{[^}]*\bq\b/);
    expect(activity).not.toContain("clipboard");
    expect(sources["./GuestText.tsx"]).not.toMatch(/\b(title|aria-label)=/);
  });
});
