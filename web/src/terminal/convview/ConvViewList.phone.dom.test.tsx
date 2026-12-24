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

function list(turns: Turn[], opts: { phone: boolean; states?: KindStates; hl?: ConvHighlight; foldWork?: boolean }): ReactElement {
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
          {...(opts.foldWork === undefined ? {} : { foldWork: opts.foldWork })}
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

describe("a prompt with pictures", () => {
  const picture: Turn["items"][number] = { item: "Image", mime: "image/png", sha256: null, inline_bytes: null, width: null, height: null };
  const said: Turn["items"][number] = { item: "Prose", text: "look at this" };
  const label = (turns: Turn[], phone: boolean, states?: KindStates): (string | null)[] =>
    [...render(list(turns, { phone, states })).container.querySelectorAll('[data-testid="convview-pictures"]')].map((e) => e.textContent);

  it.each([true, false])("says how many, with its line open or folded (phone: %s)", (phone) => {
    expect(label([mkTurn(0, { items: [said, picture] })], phone)).toEqual(["1 picture"]);
    expect(label([mkTurn(0, { items: [said, picture, picture, picture] })], phone, { ...DEFAULT_KIND_STATES, mine: "folded" })).toEqual(["3 pictures"]);
  });

  it("no picture says nothing, and neither does one a tool brought into an answer", () => {
    expect(label([prompt, answer([said, picture])], false)).toEqual([]);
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

  it("the desktop list never draws the phone's run row: one dashed row per folded item with the work fold off", () => {
    const { container } = render(list([prompt, tools], { phone: false, foldWork: false }));
    expect(container.querySelectorAll('[data-testid="convview-fold"]')).toHaveLength(5);
    expect(container.querySelector('[data-testid="convview-fold"]')?.classList.contains("kb-convview__fold--run")).toBe(false);
    cleanup();
    // CVRICH1: by default the desktop groups them under its own Worked rows instead.
    const grouped = render(list([prompt, tools], { phone: false })).container;
    expect(grouped.querySelectorAll(".kb-convview__fold--run")).toHaveLength(0);
    expect(Array.from(grouped.querySelectorAll('[data-testid="convview-work"]')).map((r) => r.textContent)).toEqual([
      "Worked 3 steps 3 tool calls",
      "Worked 2 steps 2 tool calls",
    ]);
  });

  it("thinking joins a run like any folded kind, and opens with it", () => {
    const think = (text: string): Turn["items"][number] => ({ item: "Thinking", empty: false, len: text.length, text });
    const redacted: Turn["items"][number] = { item: "Thinking", empty: true, len: 700, text: null };
    const mixed = answer([redacted, think("Look at the tests."), tool("a.ts"), think("Then the fixture."), { item: "Prose", text: "found it" }]);
    const { container } = render(list([prompt, mixed], { phone: true }));
    const rows = container.querySelectorAll<HTMLElement>('[data-testid="convview-fold"]');
    // Two thoughts and a tool call are one mixed run; the redacted block is not a member.
    expect(rows).toHaveLength(1);
    expect(rows[0].textContent).toBe("3 items");
    expect(rows[0].getAttribute("data-run")).toBe("3");
    expect(container.querySelector('[data-testid="convview-work"]')).toBeNull();
    fireEvent.click(rows[0]);
    expect(container.querySelectorAll('[data-testid="convview-item"][data-kb-kind="thinking"]')).toHaveLength(2);
    expect(container.textContent).toContain("Look at the tests.");
    cleanup();
    // A run of thinking alone is named for what it is.
    const only = answer([think("First."), think("Second."), { item: "Prose", text: "ok" }]);
    const alone = render(list([prompt, only], { phone: true })).container;
    expect(alone.querySelector('[data-testid="convview-fold"]')?.textContent).toBe("2 thoughts");
    expect(alone.querySelector('[data-testid="convview-fold"]')?.getAttribute("data-kb-kind")).toBe("thinking");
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
    expect(runLabel(["thinking"])).toBe("1 thought");
    expect(runLabel(["thinking", "thinking"])).toBe("2 thoughts");
    expect(runLabel(["thinking", "tools"])).toBe("2 items");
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
