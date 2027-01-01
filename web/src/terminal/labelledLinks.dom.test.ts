// @vitest-environment jsdom
// The address behind a labelled (OSC 8) link, read from the REAL xterm: `labelledLinkAt` uses two fields of xterm
// that are not in its public types, so an upgrade that moves them must fail here.

import { Terminal } from "@xterm/xterm";
import { afterEach, describe, expect, it } from "vitest";
import { labelledLinkAt } from "./labelledLinks";

let term: Terminal | null = null;
afterEach(() => {
  term?.dispose();
  term = null;
});

const link = (uri: string, label: string): string => `\x1b]8;;${uri}\x07${label}\x1b]8;;\x07`;
async function screen(text: string): Promise<Terminal> {
  const t = new Terminal({ cols: 20, rows: 4, allowProposedApi: true });
  term = t;
  await new Promise<void>((done) => t.write(text, done));
  return t;
}

describe("labelledLinkAt", () => {
  it("gives the address on every cell of the label, also where it wraps, and nothing beside it", async () => {
    const t = await screen(`see ${link("https://a.dev/x", "the docs that wrap round")} z`);
    for (const [x, y] of [[5, 0], [20, 0], [1, 1], [8, 1]]) expect(labelledLinkAt(t, x, y), `${x},${y}`).toBe("https://a.dev/x");
    for (const [x, y] of [[4, 0], [9, 1], [10, 1], [1, 2], [1, 99]]) expect(labelledLinkAt(t, x, y), `${x},${y}`).toBeNull();
  });

  it("knows http and https only", async () => {
    for (const uri of ["javascript:alert(1)", "file:///etc/hosts", "vscode://x/y"]) {
      expect(labelledLinkAt(await screen(link(uri, "click me")), 2, 0), uri).toBeNull();
    }
    expect(labelledLinkAt(await screen(link("http://a.dev", "click me")), 2, 0)).toBe("http://a.dev");
  });
});
