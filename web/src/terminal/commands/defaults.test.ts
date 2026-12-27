// CMDSCHEMA — the shipped defaults validate clean, and every command or chord
// records where it was verified or says it was not.

import { describe, expect, it } from "vitest";
import { DEFAULT_CATALOGUE } from "./defaults";
import { KEY_NAMES } from "../phone/keys";
import { PROVENANCE_SOURCES, validateCatalogue, validDate } from "./schema";

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const nodeFs = (globalThis as any).process.getBuiltinModule("node:fs") as {
  readFileSync(path: string, enc: "utf8"): string;
};
const here = (rel: string): string => decodeURIComponent(new URL(rel, import.meta.url).pathname);

/** The omp extension commands registered by the kb-memory plugin's hook. */
const HOOK_REGISTERED = ["kb-context", "kb-desk", "kb-slate", "kb-distill"];

describe("shipped defaults", () => {
  // Twin: `shipped_defaults_validate_clean` (kb-server `terminal/commands.rs`).
  it("validate clean", () => {
    expect(validateCatalogue(DEFAULT_CATALOGUE)).toEqual([]);
  });

  it("ship claude and omp only", () => {
    expect(Object.keys(DEFAULT_CATALOGUE.harnesses).sort()).toEqual(["claude", "omp"]);
  });

  // Twin: `shipped_defaults_carry_provenance` (kb-server `terminal/commands.rs`).
  it("every command and chord carries exactly one of verified / unverified", () => {
    const hook = nodeFs.readFileSync(here("../../../../plugins/kb-memory/hooks/kb-omp.ts"), "utf8");
    for (const name of HOOK_REGISTERED) expect(hook.includes(`cmd("${name}"`), name).toBe(true);
    let seen = 0;
    for (const [h, cat] of Object.entries(DEFAULT_CATALOGUE.harnesses)) {
      for (const g of cat.groups) {
        for (const item of g.items) {
          if (item.kind === "reply") continue;
          seen++;
          const flagged = item.unverified === true;
          const has = item.verified !== undefined;
          expect(flagged !== has, `${h}/${item.id}: exactly one of verified / unverified`).toBe(true);
        }
      }
    }
    expect(seen).toBeGreaterThan(0);
  });

  it("the omp extension commands are verified against the hook source", () => {
    const omp = DEFAULT_CATALOGUE.harnesses.omp.groups.flatMap((g) => g.items);
    for (const name of HOOK_REGISTERED) {
      expect(omp.find((i) => i.id === name)?.verified?.source, name).toBe("source");
    }
  });

  it("the raw defaults carry a closed source, a real past ISO date and a short https ref", () => {
    const raw = JSON.parse(nodeFs.readFileSync(here("./defaults.json"), "utf8")) as {
      harnesses: Record<string, { groups: { items: Record<string, unknown>[] }[] }>;
    };
    // One day of slack: a date written in a timezone ahead of UTC is not "future".
    const tomorrow = new Date(Date.now() + 86_400_000).toISOString().slice(0, 10);
    for (const [h, cat] of Object.entries(raw.harnesses)) {
      for (const g of cat.groups) {
        for (const item of g.items) {
          if (item.kind === "reply") continue;
          const v = item.verified as { source: string; date: string; ref?: string } | undefined;
          if (v === undefined) continue;
          const at = `${h}/${String(item.id)}`;
          expect(PROVENANCE_SOURCES as readonly string[], at).toContain(v.source);
          expect(validDate(v.date), at).toBe(true);
          expect(v.date <= tomorrow, `${at}: date in the future`).toBe(true);
          if (v.ref !== undefined) {
            expect(v.ref.startsWith("https://"), at).toBe(true);
            expect(v.ref.length, at).toBeLessThanOrEqual(120);
          }
          expect(Object.keys(v).every((k) => ["source", "date", "ref"].includes(k)), at).toBe(true);
        }
      }
    }
  });

  it("an item flagged unverified that also carries verified is a conflict", () => {
    const base = { id: "x", kind: "command", label: "/x", text: "/x" };
    const both = { ...base, unverified: true, verified: { source: "docs", date: "2026-11-29" } };
    const cat = (item: object) => ({ schema: "kb-term-commands/1", harnesses: { claude: { groups: [{ id: "g", label: "G", items: [item] }] } } });
    expect(validateCatalogue(cat(both)).map((e) => e.code)).toEqual(["conflicting-provenance"]);
    expect(validateCatalogue(cat(base))).toEqual([]); // a user overlay entry needs neither
  });

  it("every command is a paste (slash text goes in as a paste, never a run) with a description", () => {
    for (const cat of Object.values(DEFAULT_CATALOGUE.harnesses)) {
      for (const g of cat.groups) {
        for (const item of g.items) {
          expect(item.mode === undefined || item.mode === "paste", item.id).toBe(true);
          if (item.kind !== "reply") expect((item.description ?? "").length, item.id).toBeGreaterThan(0);
          if (item.kind === "command") expect(item.text?.startsWith("/") ?? false, item.id).toBe(true);
        }
      }
    }
  });

  it("each harness carries the migrated quick replies", () => {
    for (const [harness, cat] of Object.entries(DEFAULT_CATALOGUE.harnesses)) {
      const g = cat.groups.find((x) => x.id === "replies");
      // "orchestrate" is a word omp itself knows.
      const along = harness === "omp" ? ["+in parallel", "+orchestrate"] : ["+in parallel"];
      expect(g?.items.map((i) => i.text)).toEqual(["yes, proceed", "continue", "run the tests", "commit and push", ...along]);
    }
  });
});

// OMPCMD: omp gets the same keys and built-ins as claude, labelled for omp.
describe("omp palette parity", () => {
  const ompGroup = (id: string) => DEFAULT_CATALOGUE.harnesses.omp.groups.find((g) => g.id === id);
  const ompItems = () => DEFAULT_CATALOGUE.harnesses.omp.groups.flatMap((g) => g.items);

  it("omp keys group sits between slash and replies with claude's ids", () => {
    const ids = DEFAULT_CATALOGUE.harnesses.omp.groups.map((g) => g.id);
    expect(ids.indexOf("keys")).toBe(ids.indexOf("slash") + 1);
    expect(ids.indexOf("replies")).toBe(ids.indexOf("keys") + 1);
    const keys = ompGroup("keys")?.items ?? [];
    expect(keys.map((i) => [i.id, i.keys])).toEqual([
      ["esc", ["Esc"]],
      ["esc-esc", ["Esc", "Esc"]],
      ["cycle-mode", ["S-Tab"]],
      ["interrupt", ["C-c"]],
    ]);
    expect(keys.map((i) => i.label)).toEqual([
      "Interrupt",
      "Esc Esc (empty editor)",
      "Cycle thinking level",
      "Clear draft (twice exits)",
    ]);
    expect(keys[1].description).toContain("double-escape");
    expect(keys[3].description).not.toContain("without saving");
  });

  it("omp slash group is exactly the 15 built-ins in order", () => {
    expect(ompGroup("slash")?.items.map((i) => i.id)).toEqual([
      "compact", "shake", "tree", "model", "resume", "session", "context", "usage",
      "plan", "todo", "jobs", "hub", "retry", "new", "exit",
    ]);
  });

  it("no omp chord uses C-d and every key is in KeyName", () => {
    for (const i of ompItems()) {
      for (const k of i.keys ?? []) {
        expect(k, i.id).not.toBe("C-d");
        expect(KEY_NAMES as readonly string[], i.id).toContain(k);
      }
    }
  });

  it("the new omp items are unverified paste commands with no verified key", () => {
    const old = ["compact", "shake", "tree"];
    const fresh = [
      ...(ompGroup("slash")?.items ?? []).filter((i) => !old.includes(i.id)),
      ...(ompGroup("keys")?.items ?? []),
    ];
    expect(fresh).toHaveLength(16);
    for (const i of fresh) {
      expect(i.unverified, i.id).toBe(true);
      expect(i.verified, i.id).toBeUndefined();
      if (i.kind === "command") expect(i.mode, i.id).toBe("paste");
    }
  });

  it("new and exit say what they do to the session", () => {
    const slash = ompGroup("slash")?.items ?? [];
    expect(slash.find((i) => i.id === "new")?.description).toBe("Starts a new session; the current one is left.");
    expect(slash.find((i) => i.id === "exit")?.description).toBe("Exits omp.");
  });

  it("claude's key ids and labels are unchanged", () => {
    const keys = DEFAULT_CATALOGUE.harnesses.claude.groups.find((g) => g.id === "keys")?.items ?? [];
    expect(keys.map((i) => [i.id, i.label])).toEqual([
      ["esc", "Esc"],
      ["esc-esc", "Esc Esc"],
      ["cycle-mode", "Cycle mode"],
      ["interrupt", "Ctrl-C"],
    ]);
  });
});
