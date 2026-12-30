// New project on a phone, pinned as source (jsdom has no layout).
import { describe, expect, it } from "vitest";

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as { readFileSync(path: string, enc: "utf8"): string };
const css = fs.readFileSync(decodeURIComponent(new URL("./newProject.css", import.meta.url).pathname), "utf8");

describe("New project", () => {
  it("its quiet buttons are full touch targets on a phone", () => {
    const phone = css.slice(css.indexOf("@media (pointer: coarse), (max-width: 860px)"));
    expect(phone).toMatch(/\.kb-newproj__quiet\s*\{\s*min-width:\s*var\(--touch-min\);\s*min-height:\s*var\(--touch-min\);/);
  });

  it("a long path breaks in its own place and never widens the dialog", () => {
    const path = /\.kb-newproj__path\s*\{([^}]*)\}/.exec(css)?.[1] ?? "";
    expect(path).toMatch(/min-width:\s*0/);
    expect(path).toMatch(/overflow-wrap:\s*anywhere/);
  });
});
