// CVTYPE - the desktop Conversation view stays open while the operator types: the ONLY data-path close is a
// bare Enter. TerminalPanel owns the xterm `onData` handler and cannot be mounted here, so this pins the
// source (the repo's drift-test pattern) and the real behaviour is the e2e `spa-terminal-convview-type`.

import { describe, expect, it } from "vitest";

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as { readFileSync(path: string, enc: "utf8"): string };
const src = fs.readFileSync(decodeURIComponent(new URL("../TerminalPanel.tsx", import.meta.url).pathname), "utf8");

function onDataBody(): string {
  const start = src.indexOf("term.onData((data) => {");
  expect(start).toBeGreaterThan(-1);
  const end = src.indexOf("\n      });", start);
  expect(end).toBeGreaterThan(start);
  return src.slice(start, end);
}

describe("desktop: only a bare Enter closes the view from the data path", () => {
  it("the onData handler has exactly one view close and it is guarded by data === \"\\r\"", () => {
    const body = onDataBody();
    const closes = body.match(/closeConvRef\.current\(/g) ?? [];
    expect(closes).toHaveLength(1);
    expect(body).toMatch(/if \(data === "\\r" && convOpenRef\.current\) closeConvRef\.current\("enter"\);/);
  });

  it("no other term.onData / onBinary / onKey handler closes the view", () => {
    const rest = src.replace(onDataBody(), "");
    for (const m of rest.matchAll(/closeConvRef\.current\(([^)]*)\)/g)) {
      // The remaining closes are the Escape keydown listener, not a data path.
      expect(m[1]).toBe('"esc"');
    }
  });
});
