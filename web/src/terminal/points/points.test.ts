import { describe, expect, it } from "vitest";
import { langOf, pointsOf, sentence } from "./points";

const labels = (answer: string): string => pointsOf(answer).map((p) => p.label).join("");

describe("pointsOf", () => {
  it("reads the ways an agent letters what it proposes", () => {
    expect(labels("- **A.** One\n- **B.** Two")).toBe("AB");
    expect(labels("**A: One** and more\n\n**B: Two**")).toBe("AB");
    expect(labels("### A) One\ntext\n### B) Two\ntext")).toBe("AB");
    expect(labels("A. One\nB. Two\nC. Three")).toBe("ABC");
    expect(labels("- **B** — Rules\n- **C** — Model\n- **E** — Buttons")).toBe("BCE");
    expect(labels("(A) One\n(B) Two")).toBe("AB");
  });

  it("reads a table by its first cell, with what the second one says", () => {
    const table = "| | What | Why |\n|---|---|---|\n| **A** | Say the [rules](x.md) `once` | often |\n| **B** | Model | 40 |";
    expect(pointsOf(table)).toEqual([
      { label: "A", text: "Say the rules once", full: "Say the rules once. often" },
      { label: "B", text: "Model", full: "Model. 40" },
    ]);
  });

  it("takes the last list, and no letters that only stand at the start of a line", () => {
    expect(labels("A. Old\nB. Old\n\nNow:\n\nA. New\nB. New\nC. New")).toBe("ABC");
    expect(pointsOf("A. Old\nB. Old\n\nA. New\nB. Newer")[1].text).toBe("Newer");
    for (const none of ["A plan is ready.\nBoth are done.", "A. Only one", "```\nA. x\nB. y\n```", "B. y\nA. x"]) {
      expect(pointsOf(none), none).toEqual([]);
    }
  });

  it("counts numbered lines only where the answer asks something", () => {
    const steps = "1. Built it\n2. Tested it";
    expect(pointsOf(steps)).toEqual([]);
    expect(labels(`${steps}\n\nWhich one first?`)).toBe("12");
    expect(labels(`Dimmi cosa fare:\n\n${steps}`)).toBe("12");
  });

  it("cuts a long text", () => {
    expect(pointsOf(`A. ${"word ".repeat(60)}\nB. x`)[0].text.length).toBeLessThanOrEqual(90);
  });
});

describe("sentence", () => {
  it("is in the language of the answer", () => {
    expect(langOf("Ho fatto il lavoro e non ci sono errori: la pagina è pronta per te.")).toBe("it");
    expect(langOf("The work is done and the page is ready for you to try.")).toBe("en");
  });
  it("names the points as a person would", () => {
    expect(sentence("it", ["B"], true)).toBe("Procedi con il punto B.");
    expect(sentence("it", ["B", "C", "E"], true)).toBe("Procedi con i punti B, C e E, in parallelo.");
    expect(sentence("it", null, true)).toBe("Procedi con tutti i punti, in parallelo.");
    expect(sentence("en", ["1", "3"], false)).toBe("Go on with points 1 and 3.");
    expect(sentence("en", null, false)).toBe("Go on with all of the points.");
  });
});
