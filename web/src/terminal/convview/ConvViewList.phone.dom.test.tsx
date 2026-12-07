// @vitest-environment jsdom
// PHUICONV - the turn list on the phone: a persistent copy button per turn, a fold RUN as one row,
// a split run around the find's active hit, code blocks with an overlaid copy button, and the desktop
// list keeping its own markup. The list is real; the context is the one ConvView provides.

import { afterEach, describe, expect, it } from "vitest";
import { cleanup, fireEvent, render } from "@testing-library/react";
import type { ReactElement } from "react";
import type { Turn } from "../../api/generated/Turn";
import { ConvPhoneContext } from "./ConvIcon";
import { ConvHighlightContext, NO_HIGHLIGHT, type ConvHighlight } from "./ConvText";
import { ConvViewList, runLabel } from "./ConvViewList";
import { DEFAULT_KIND_STATES, groupTurns, type KindStates } from "./convKinds";
import { EMPTY_CTX } from "./convLinks";
import { mkTurn } from "./convTurnsFixture.testutil";

const tool = (headline: string, name = "Read", raw = "") =>
  ({
    item: "ToolCall",
    name,
    kind: name === "Bash" ? "shell" : "other",
    headline,
    input_view: { kind: "Small", pretty: "" },
    result: { preview: "ok", is_error: false, raw },
    unpaired: false,
    path_for_link: null,
  }) as Turn["items"][number];

const prompt = mkTurn(0, { items: [{ item: "Prose", text: "run the tests" }] });
const answer = (items: Turn["items"]): Turn => mkTurn(1, { role: "assistant", items });

function list(turns: Turn[], opts: { phone: boolean; states?: KindStates; hl?: ConvHighlight }): ReactElement {
  const g = groupTurns(turns);
  return (
    <ConvPhoneContext.Provider value={opts.phone}>
      <ConvHighlightContext.Provider value={opts.hl ?? NO_HIGHLIGHT}>
        <ConvViewList
          blocks={g.blocks}
          hiddenSubagent={0}
          visibleCount={turns.length}
          total={turns.length}
          canLoadOlder={false}
          loadingOlder={false}
          onLoadOlder={() => undefined}
          states={opts.states ?? DEFAULT_KIND_STATES}
          linkCtx={EMPTY_CTX}
          presumed={false}
          place={null}
          onPlace={() => undefined}
          onAtEnd={() => undefined}
        />
      </ConvHighlightContext.Provider>
    </ConvPhoneContext.Provider>
  );
}

afterEach(cleanup);

describe("copy per turn", () => {
  const turns = [prompt, answer([{ item: "Prose", text: "all green" }])];

  it("every turn has ONE copy button with the shared Copy glyph at 20 px, keeping its test id and label", () => {
    const { container } = render(list(turns, { phone: true }));
    const prompts = container.querySelectorAll('[data-testid="convview-copy-prompt"]');
    const answers = container.querySelectorAll('[data-testid="convview-copy-answer"]');
    expect(prompts).toHaveLength(1);
    expect(answers).toHaveLength(1);
    for (const b of [...prompts, ...answers]) {
      expect(b.getAttribute("aria-label")).toMatch(/^Copy (prompt|answer)$/);
      const svg = b.querySelector("svg")!;
      expect(svg.getAttribute("width")).toBe("20");
      expect(svg.classList.contains("kb-convview__phoneico")).toBe(true);
    }
    // One button per turn side: the turn head holds exactly one.
    for (const head of container.querySelectorAll(".kb-convview__turnhead")) expect(head.querySelectorAll("button")).toHaveLength(1);
  });

  it("the desktop list keeps its private 14 px copy glyph", () => {
    const { container } = render(list(turns, { phone: false }));
    const svg = container.querySelector('[data-testid="convview-copy-prompt"] svg')!;
    expect(svg.getAttribute("width")).toBe("14");
    expect(svg.classList.contains("kb-convview__icon")).toBe(true);
  });
});

describe("a fold run", () => {
  const tools = answer([tool("a.ts"), tool("b.ts"), tool("c.ts"), { item: "Prose", text: "found it" }, tool("d.ts"), tool("e.ts")]);

  it("collapses consecutive folded items into one summary row per run", () => {
    const { container } = render(list([prompt, tools], { phone: true }));
    const rows = container.querySelectorAll<HTMLElement>('[data-testid="convview-fold"]');
    // Three tools, then the open prose, then two tools: two runs, not five dashed rows.
    expect(rows).toHaveLength(2);
    expect(rows[0].textContent).toBe("3 tool calls");
    expect(rows[1].textContent).toBe("2 tool calls");
    expect(rows[0].getAttribute("data-run")).toBe("3");
    expect(rows[0].querySelectorAll("svg")).toHaveLength(2);
    expect(rows[0].getAttribute("aria-label")).toBe("Show 3 tool calls");
    // The folded bodies are not in the DOM.
    expect(container.textContent).not.toContain("a.ts");
  });

  it("a tap opens every item of that run and leaves the other run folded", () => {
    const { container } = render(list([prompt, tools], { phone: true }));
    fireEvent.click(container.querySelectorAll('[data-testid="convview-fold"]')[0]);
    expect(container.querySelectorAll('[data-testid="convview-fold"]')).toHaveLength(1);
    expect(container.querySelectorAll('[data-testid="convview-toolline"]')).toHaveLength(3);
    expect(container.textContent).toContain("a.ts");
    expect(container.textContent).not.toContain("d.ts");
  });

  it("the desktop list keeps one dashed row per folded item", () => {
    const { container } = render(list([prompt, tools], { phone: false }));
    expect(container.querySelectorAll('[data-testid="convview-fold"]')).toHaveLength(5);
    expect(container.querySelector('[data-testid="convview-fold"]')?.classList.contains("kb-convview__fold--run")).toBe(false);
  });

  it("the find's active hit splits its run: that line shows open, the rest stay summarised", () => {
    const hl = { query: "b.ts", activeKey: `${tools.id}:1` };
    const { container } = render(list([prompt, tools], { phone: true, hl }));
    const rows = Array.from(container.querySelectorAll<HTMLElement>('[data-testid="convview-fold"]')).map((r) => r.textContent);
    expect(rows).toEqual(["1 tool call", "1 tool call", "2 tool calls"]);
    expect(container.querySelectorAll('[data-testid="convview-toolline"]')).toHaveLength(1);
    expect(container.querySelector('[data-testid="convview-toolline"]')?.textContent).toContain("b.ts");
  });

  it("an open kind is not folded, and mixed kinds are one run named by count", () => {
    const mixed = answer([tool("a.ts"), tool("ls", "Bash")]);
    const { container } = render(list([prompt, mixed], { phone: true }));
    const rows = container.querySelectorAll<HTMLElement>('[data-testid="convview-fold"]');
    expect(rows).toHaveLength(1);
    expect(rows[0].textContent).toBe("2 items");
    cleanup();
    const open = render(list([prompt, mixed], { phone: true, states: { ...DEFAULT_KIND_STATES, tools: "open" } }));
    // Tools open: the Read call is a line, the shell call is the lone folded row.
    expect(open.container.querySelectorAll('[data-testid="convview-toolline"]')).toHaveLength(1);
    expect(open.container.querySelector('[data-testid="convview-fold"]')?.textContent).toBe("1 shell command");
  });
});

describe("runLabel", () => {
  it("names a single-kind run by its kind and a mixed one by its count", () => {
    expect(runLabel(["tools"])).toBe("1 tool call");
    expect(runLabel(["tools", "tools", "tools"])).toBe("3 tool calls");
    expect(runLabel(["shell", "shell"])).toBe("2 shell commands");
    expect(runLabel(["claude"])).toBe("1 answer");
    expect(runLabel(["tools", "shell"])).toBe("2 items");
  });
});

describe("code blocks", () => {
  const code = answer([{ item: "Prose", text: "run:\n\n```sh\nnpm test\n```\n" }]);

  it("the phone's copy button wears the shared Copy glyph; the desktop's keeps the private one", () => {
    const phone = render(list([prompt, code], { phone: true })).container;
    const pb = phone.querySelector('[data-testid="convmd-copy"]')!;
    expect(pb.getAttribute("aria-label")).toBe("Copy code");
    expect(pb.querySelector("svg")?.getAttribute("width")).toBe("20");
    expect(pb.querySelector("svg")?.classList.contains("kb-convview__phoneico")).toBe(true);
    // The language tag and the button stay inside the code box, with no extra header content.
    expect(phone.querySelector(".kb-cvmd__codehead .kb-cvmd__lang")?.textContent).toBe("sh");
    cleanup();
    const desktop = render(list([prompt, code], { phone: false })).container;
    const db = desktop.querySelector('[data-testid="convmd-copy"]')!;
    expect(db.querySelector("svg")?.getAttribute("width")).toBe("14");
    expect(db.querySelector("svg")?.classList.contains("kb-cvmd__copyicon")).toBe(true);
  });
});
