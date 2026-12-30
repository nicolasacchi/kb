// OMPKEYS — the choice bar's key map: goldens per (harness, request kind), and the properties that must hold
// for every plan (names in the relay's closed list, no guessed omp key).

import { describe, expect, it } from "vitest";
import type { BlockedRequest } from "../../api/generated/BlockedRequest";
import { OMP_QUESTION_HOW, READONLY_HINT, choiceKeysFor, requestKey, type ChoicePlan } from "./choiceKeys";
import { CHOICE_ACTIONS, CHOICE_DIGITS_MORE, CHOICE_DIGITS_PRIMARY, KEY_NAMES } from "./keys";

const perm: BlockedRequest = { kind: "permission", tool: "bash" };
const ask: BlockedRequest = { kind: "question", question: "Which?", options: ["Alpha", "Beta"] };
const plan: BlockedRequest = { kind: "plan", summary: "Ship it" };

/** `id:seq` for every button of a keys plan, so a golden reads as one list. */
function flat(p: ChoicePlan): string[] {
  if (p.mode !== "keys") throw new Error("not a keys plan");
  return [...p.buttons, ...p.more].map((b) => `${b.id}:${b.seq.join("+")}`);
}

describe("claude: today's bar, byte-identical", () => {
  const today = [
    ...CHOICE_DIGITS_PRIMARY.map((k) => `${k}:${k}`),
    ...CHOICE_DIGITS_MORE.map((k) => `${k}:${k}`),
    ...CHOICE_ACTIONS.map((a) => `${a.name}:${a.name}`),
  ];
  it("golden", () => {
    expect(today).toEqual(["1:1", "2:2", "3:3", "4:4", "5:5", "6:6", "7:7", "8:8", "9:9", "y:y", "n:n", "Enter:Enter", "Esc:Esc", "Up:Up", "Down:Down"]);
  });
  for (const [name, req] of [["permission", perm], ["question", ask], ["plan", plan], ["absent", undefined]] as const) {
    it(`${name}: every button sends exactly its own key, in today's order`, () => {
      const p = choiceKeysFor("claude", req);
      expect(p.mode).toBe("keys");
      expect([...flat(p)].sort()).toEqual([...today].sort());
      if (p.mode === "keys") {
        expect(p.buttons.map((b) => b.id)).toEqual(["1", "2", "3", "4", ...CHOICE_ACTIONS.map((a) => a.name)]);
        expect(p.more.map((b) => b.id)).toEqual([...CHOICE_DIGITS_MORE]);
        expect(p.options).toEqual([]);
      }
    });
  }
});

describe("omp: only observed keys", () => {
  it("permission: Esc denies, movers and Enter; no key that trusts the selection to be where the prompt put it", () => {
    expect(flat(choiceKeysFor("omp", perm))).toEqual(["deny:Esc", "Up:Up", "Down:Down", "Enter:Enter"]);
  });
  it("question: Up, Down, Enter only, options as text", () => {
    const p = choiceKeysFor("omp", ask);
    expect(flat(p)).toEqual(["Up:Up", "Down:Down", "Enter:Enter"]);
    expect(p.mode === "keys" && p.options).toEqual(["Alpha", "Beta"]);
  });
  it("only the question says how it is answered: elsewhere the buttons do", () => {
    const how = (h: string, req: BlockedRequest): string | undefined => {
      const p = choiceKeysFor(h, req);
      return p.mode === "keys" ? p.how : undefined;
    };
    expect(how("omp", ask)).toBe(OMP_QUESTION_HOW);
    expect(how("omp", perm)).toBeUndefined();
    expect(how("claude", ask)).toBeUndefined();
  });
  it("plan review, an absent request: read-only with the hint", () => {
    expect(choiceKeysFor("omp", plan)).toEqual({ mode: "readonly", options: [], hint: READONLY_HINT });
    expect(choiceKeysFor("omp", undefined)).toEqual({ mode: "readonly", options: [], hint: READONLY_HINT });
  });
  it("no omp plan has a digit, y, n, and the question plan has no Esc", () => {
    for (const req of [perm, ask]) {
      const names = flat(choiceKeysFor("omp", req)).flatMap((s) => s.split(":")[1].split("+"));
      for (const bad of ["1", "2", "3", "4", "5", "6", "7", "8", "9", "y", "n"]) expect(names).not.toContain(bad);
    }
    expect(flat(choiceKeysFor("omp", ask)).join(" ")).not.toContain("Esc");
  });
});

describe("any other harness is read-only", () => {
  for (const h of ["codex", "grok", "opencode", ""]) {
    it(`"${h}"`, () => {
      expect(choiceKeysFor(h, perm)).toEqual({ mode: "readonly", options: [], hint: READONLY_HINT });
      expect(choiceKeysFor(h, ask)).toEqual({ mode: "readonly", options: ["Alpha", "Beta"], hint: READONLY_HINT });
    });
  }
});

describe("every sequence uses relay key names and is never empty", () => {
  it("holds across the matrix", () => {
    for (const h of ["claude", "omp", "codex", ""]) {
      for (const req of [perm, ask, plan, undefined]) {
        const p = choiceKeysFor(h, req);
        if (p.mode !== "keys") continue;
        for (const b of [...p.buttons, ...p.more]) {
          expect(b.seq.length).toBeGreaterThan(0);
          for (const k of b.seq) expect((KEY_NAMES as readonly string[]).includes(k)).toBe(true);
        }
      }
    }
  });
});

describe("requestKey", () => {
  const base = { blocked: true, blocked_since_unix: 100, request: { kind: "question", tool: "ask", summary: "s", question: "q", options: ["a", "b"] } } as const;
  const key = requestKey(base as never);
  it("is stable for equal input", () => {
    expect(requestKey(JSON.parse(JSON.stringify(base)))).toBe(key);
  });
  it("changes when any field changes", () => {
    const variants: unknown[] = [
      { ...base, blocked_since_unix: 101 },
      { ...base, request: { ...base.request, kind: "permission" } },
      { ...base, request: { ...base.request, tool: "bash" } },
      { ...base, request: { ...base.request, summary: "t" } },
      { ...base, request: { ...base.request, question: "r" } },
      { ...base, request: { ...base.request, options: ["a", "c"] } },
      { ...base, request: undefined },
    ];
    for (const v of variants) expect(requestKey(v as never)).not.toBe(key);
  });
});
