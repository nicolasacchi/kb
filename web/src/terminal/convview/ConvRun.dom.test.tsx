// @vitest-environment jsdom
// RUN - the Run button of a shell code block: offered only inside a run context, two steps before
// anything is sent, switched off with a reason when the command or the agent is not ready, never in
// the turn still being written or in a thinking row; and the host's send through the drive call.
// Run here, the block's second action, is pinned in ConvExec.dom.test.tsx; here only where the two
// meet: what the host offers, and a block that has one without the other.
// Everything here is invented.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, renderHook } from "@testing-library/react";
import type { ReactElement } from "react";
import type { Item } from "../../api/generated/Item";
import type * as ArtifactHost from "../../hooks/useArtifactHost";
import { DriveError } from "../phone/driveApi";
import type * as DriveApi from "../phone/driveApi";
import { CONFIRM_DWELL_MS, type ConvExecEntry, type ConvExecValue } from "./ConvExec";
import { __resetConvMarkdownCache, ConvMarkdown } from "./ConvMarkdown";
import {
  ConvRunContext,
  RUN_ARM_MS,
  RUN_CONFIRM_TITLE,
  RUN_FAILED_MS,
  RUN_FAILED_TEXT,
  RUN_REFUSAL_TITLE,
  RUN_SENT_MS,
  RUN_SENT_TEXT,
  RUN_STATE_TITLE,
  RUN_TITLE,
  useConvRunHost,
  type ConvRunResult,
  type ConvRunState,
  type ConvRunValue,
} from "./ConvRun";
import { ConvHighlightContext, NO_HIGHLIGHT } from "./ConvText";
import { ConvViewList } from "./ConvViewList";
import { groupTurns, type KindStates } from "./convKinds";
import { EMPTY_CTX } from "./convLinks";
import { mkTurn } from "./convTurnsFixture.testutil";
import { ConvProvisionalContext } from "./tailContext";

// The one write to the terminal is the drive call; the host's use of it is pinned at the end.
const h = vi.hoisted(() => ({ sendText: vi.fn(), identity: null as unknown }));
vi.mock("../phone/driveApi", async (importOriginal) => ({ ...(await importOriginal<typeof DriveApi>()), sendText: h.sendText }));
// The host reads `terminal.exec` from the shared identity; null is a daemon that has not answered.
vi.mock("../../hooks/useArtifactHost", async (importOriginal) => ({ ...(await importOriginal<typeof ArtifactHost>()), useIdentity: () => h.identity }));

const TURN = "t-000000000001";
const KEY = `${TURN}:0`;
const FENCE = "```";
const fence = (lang: string, body: string): string => `Try this:\n\n${FENCE}${lang}\n${body}\n${FENCE}`;

interface FakeRun extends ConvRunValue {
  calls: string[];
  /** Settle the request in flight. */
  settle(r: ConvRunResult): void;
}

function fakeRun(state: ConvRunState = "ready"): FakeRun {
  const calls: string[] = [];
  let settle: (r: ConvRunResult) => void = () => undefined;
  return {
    state,
    calls,
    run: (command) => {
      calls.push(command);
      return new Promise<ConvRunResult>((resolve) => {
        settle = resolve;
      });
    },
    settle: (r) => settle(r),
  };
}

function view(text: string, value: ConvRunValue | null, provisional: string | null = null): ReactElement {
  return (
    <ConvRunContext.Provider value={value}>
      <ConvProvisionalContext.Provider value={provisional}>
        <div className="kb-convview">
          <ConvMarkdown text={text} ctx={EMPTY_CTX} hitKey={KEY} />
        </div>
      </ConvProvisionalContext.Provider>
    </ConvRunContext.Provider>
  );
}

const runBtn = (root: ParentNode): HTMLButtonElement | null => root.querySelector<HTMLButtonElement>('[data-testid="convmd-run"]');
const runStatus = (root: ParentNode): HTMLElement | null => root.querySelector<HTMLElement>('[data-testid="convmd-run-status"]');
const hereBtn = (root: ParentNode): HTMLButtonElement | null => root.querySelector<HTMLButtonElement>('[data-testid="convmd-exec"]');

/** A Run here host that has run nothing. */
function fakeExec(): ConvExecValue & { started: string[] } {
  const started: string[] = [];
  return { entries: new Map(), started, start: (_key, command, shell) => void started.push(`${shell}: ${command}`), dismiss: () => undefined };
}

/** The host's entries while the block of `TURN` that holds `command` runs it with bash. */
const runningHere = (command: string): ReadonlyMap<string, ConvExecEntry> =>
  new Map<string, ConvExecEntry>([[`${TURN}\nbash\n${command}`, { k: "pending", startedAt: 0 }]]);

const pass = (ms: number): void => {
  act(() => {
    vi.advanceTimersByTime(ms);
  });
};

/** Long enough after the arm for a click to be a confirm. */
const dwell = (): void => pass(CONFIRM_DWELL_MS);

async function finish(ctx: FakeRun, r: ConvRunResult): Promise<void> {
  await act(async () => {
    ctx.settle(r);
    for (let i = 0; i < 8; i += 1) await Promise.resolve();
  });
}

beforeEach(() => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  __resetConvMarkdownCache();
  h.sendText.mockReset();
  h.identity = null;
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

describe("where Run is offered", () => {
  it("without a run context the code panel is what it was", () => {
    const { container } = render(view(fence("bash", "npm test"), null));
    expect(runBtn(container)).toBeNull();
    expect(runStatus(container)).toBeNull();
    const box = container.querySelector('[data-testid="convmd-codebox"]')!;
    expect(box.hasAttribute("data-run")).toBe(false);
    expect([...box.children].map((c) => c.tagName)).toEqual(["DIV", "PRE"]);
    expect([...box.querySelector(".kb-cvmd__copywrap")!.children].map((c) => c.tagName)).toEqual(["SPAN", "BUTTON"]);
  });

  it("a shell fence gets the button before Copy, with an icon and the name Run", () => {
    const { container } = render(view(fence("bash", "npm test"), fakeRun()));
    const b = runBtn(container)!;
    expect(b.tagName).toBe("BUTTON");
    expect(b.textContent).toBe("Run");
    expect(b.querySelector("svg")?.getAttribute("aria-hidden")).toBe("true");
    expect(b.getAttribute("title")).toBe(RUN_TITLE);
    expect(b.hasAttribute("aria-disabled")).toBe(false);
    expect(b.hasAttribute("tabindex")).toBe(false);
    const copy = container.querySelector('[data-testid="convmd-copy"]')!;
    expect(b.compareDocumentPosition(copy) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(b.parentElement).toBe(copy.parentElement);
    const status = runStatus(container)!;
    expect(status.getAttribute("role")).toBe("status");
    expect(status.textContent).toBe("");
    // Under the head, above the code.
    const box = container.querySelector('[data-testid="convmd-codebox"]')!;
    expect(box.hasAttribute("data-run")).toBe(true);
    expect([...box.children].map((c) => c.tagName)).toEqual(["DIV", "DIV", "PRE"]);
    expect(box.children[1]).toBe(status);
  });

  it("is offered for sh, shell, bash and zsh in any case, and for no other language", () => {
    for (const lang of ["sh", "shell", "bash", "zsh", "Bash", "ZSH"]) {
      const r = render(view(fence(lang, "npm test"), fakeRun()));
      expect(runBtn(r.container), lang).not.toBeNull();
      r.unmount();
    }
    for (const lang of ["python", "text", "", "console", "json"]) {
      const r = render(view(fence(lang, "npm test"), fakeRun()));
      expect(runBtn(r.container), lang).toBeNull();
      expect(runStatus(r.container), lang).toBeNull();
      expect(r.container.querySelector('[data-testid="convmd-copy"]'), lang).not.toBeNull();
      r.unmount();
    }
  });

  it("is not rendered in the turn that is still being written", () => {
    const text = fence("bash", "npm test");
    const { container, rerender } = render(view(text, fakeRun(), TURN));
    expect(runBtn(container)).toBeNull();
    expect(runStatus(container)).toBeNull();
    // Another turn in progress does not hide it; nor does the turn finishing.
    rerender(view(text, fakeRun(), "t-000000000002"));
    expect(runBtn(container)).not.toBeNull();
    rerender(view(text, fakeRun(), null));
    expect(runBtn(container)).not.toBeNull();
  });

  it("a context without Run here has only Run; one without the agent shell escape has only Run here", () => {
    const plain = render(view(fence("bash", "npm test"), fakeRun()));
    expect(hereBtn(plain.container)).toBeNull();
    expect(plain.container.querySelector('[data-testid="convmd-exec-result"]')).toBeNull();
    plain.unmount();
    const exec = fakeExec();
    const ctx = fakeRun("busy");
    const { container } = render(view(fence("zsh", "npm test"), { ...ctx, agentShell: false, exec }));
    expect(runBtn(container)).toBeNull();
    expect(runStatus(container)).toBeNull();
    const here = hereBtn(container)!;
    expect(here.textContent).toBe("Run here");
    expect(here.hasAttribute("aria-disabled")).toBe(false);
    const box = container.querySelector('[data-testid="convmd-codebox"]')!;
    expect(box.hasAttribute("data-run")).toBe(true);
    // Its note under the head, its result under the code.
    expect([...box.children].map((c) => c.tagName)).toEqual(["DIV", "DIV", "PRE", "DIV"]);
    fireEvent.click(here);
    expect(exec.started).toEqual([]);
    dwell();
    fireEvent.click(here);
    expect(exec.started).toEqual(["zsh: npm test"]);
    expect(ctx.calls).toEqual([]);
  });

  it("with both, the block's running command switches Run off", () => {
    const ctx = fakeRun();
    const exec = fakeExec();
    const text = fence("bash", "npm test");
    const { container, rerender } = render(view(text, { ...ctx, exec }));
    const b = runBtn(container)!;
    fireEvent.click(b);
    expect(b.textContent).toBe("Confirm");
    // The host marks the block's entry pending: an armed Run disarms and stays off.
    rerender(view(text, { ...ctx, exec: { ...exec, entries: runningHere("npm test") } }));
    expect(b.textContent).toBe("Run");
    expect(b.getAttribute("aria-disabled")).toBe("true");
    expect(hereBtn(container)!.getAttribute("aria-disabled")).toBe("true");
    fireEvent.click(b);
    dwell();
    fireEvent.click(b);
    expect(ctx.calls).toEqual([]);
    // Another block's command does not.
    rerender(view(text, { ...ctx, exec: { ...exec, entries: runningHere("make") } }));
    expect(b.hasAttribute("aria-disabled")).toBe(false);
  });
});

describe("two steps", () => {
  it("the first click arms and shows what will be typed; the second sends it once", async () => {
    const ctx = fakeRun();
    const { container } = render(view(fence("bash", "npm test"), ctx));
    const b = runBtn(container)!;
    const status = runStatus(container)!;
    fireEvent.click(b);
    expect(ctx.calls).toEqual([]);
    expect(b.textContent).toBe("Confirm");
    expect(b.getAttribute("title")).toBe(RUN_CONFIRM_TITLE);
    expect(b.hasAttribute("aria-disabled")).toBe(false);
    expect(status.textContent).toBe("!npm test");
    dwell();
    fireEvent.click(b);
    expect(ctx.calls).toEqual(["npm test"]);
    // In flight: switched off, a further click sends nothing.
    expect(b.getAttribute("aria-disabled")).toBe("true");
    fireEvent.click(b);
    expect(ctx.calls).toEqual(["npm test"]);
    await finish(ctx, { ok: true });
    expect(status.textContent).toBe(RUN_SENT_TEXT);
    expect(RUN_SENT_TEXT).toBe("Sent to the terminal");
    expect(b.textContent).toBe("Run");
    expect(b.hasAttribute("aria-disabled")).toBe(false);
    pass(RUN_SENT_MS);
    expect(status.textContent).toBe("");
    // The arm timer of the first click is gone: nothing changes later either.
    pass(RUN_ARM_MS);
    expect(b.textContent).toBe("Run");
    expect(ctx.calls).toEqual(["npm test"]);
  });

  it("sends the command the block holds, not its text: the prompt marker and the comment are gone", () => {
    const ctx = fakeRun();
    const { container } = render(view(fence("sh", "# the unit tests\n% make check \\\n  --quiet"), ctx));
    const b = runBtn(container)!;
    fireEvent.click(b);
    expect(runStatus(container)!.textContent).toBe("!make check   --quiet");
    dwell();
    fireEvent.click(b);
    expect(ctx.calls).toEqual(["make check   --quiet"]);
  });

  it("a double click only arms, however slow its second click is", () => {
    const ctx = fakeRun();
    const { container } = render(view(fence("bash", "npm test"), ctx));
    const b = runBtn(container)!;
    fireEvent.click(b, { detail: 1 });
    fireEvent.click(b, { detail: 2 });
    expect(ctx.calls).toEqual([]);
    expect(b.textContent).toBe("Confirm");
    // A system with a long double-click time: the second click of the pair lands after the dwell.
    dwell();
    fireEvent.click(b, { detail: 2 });
    expect(ctx.calls).toEqual([]);
    expect(b.textContent).toBe("Confirm");
    fireEvent.click(b, { detail: 1 });
    expect(ctx.calls).toEqual(["npm test"]);
  });

  it("Escape disarms, and on the button it is not also the view's Escape", () => {
    const ctx = fakeRun();
    const seen: string[] = [];
    const { container } = render(<div onKeyDown={(e) => seen.push(e.key)}>{view(fence("bash", "npm test"), ctx)}</div>);
    const b = runBtn(container)!;
    fireEvent.click(b);
    expect(b.textContent).toBe("Confirm");
    fireEvent.keyDown(b, { key: "Escape" });
    expect(b.textContent).toBe("Run");
    expect(runStatus(container)!.textContent).toBe("");
    expect(seen).toEqual([]);
    // The next click arms again; it does not send.
    fireEvent.click(b);
    expect(ctx.calls).toEqual([]);
    expect(b.textContent).toBe("Confirm");
    // Disarmed, Escape is the view's again.
    fireEvent.keyDown(b, { key: "Escape" });
    fireEvent.keyDown(b, { key: "Escape" });
    expect(seen).toEqual(["Escape"]);
  });

  it("the timeout disarms", () => {
    const ctx = fakeRun();
    const { container } = render(view(fence("bash", "npm test"), ctx));
    const b = runBtn(container)!;
    fireEvent.click(b);
    pass(RUN_ARM_MS - 1);
    expect(b.textContent).toBe("Confirm");
    pass(1);
    expect(b.textContent).toBe("Run");
    expect(runStatus(container)!.textContent).toBe("");
    expect(RUN_ARM_MS).toBe(6000);
    fireEvent.click(b);
    expect(ctx.calls).toEqual([]);
  });

  it("blur, another key and a press elsewhere disarm; a key on the button does not", () => {
    const ctx = fakeRun();
    const { container } = render(view(fence("bash", "npm test"), ctx));
    const b = runBtn(container)!;
    fireEvent.click(b);
    fireEvent.keyDown(b, { key: "Enter" });
    expect(b.textContent).toBe("Confirm");
    fireEvent.blur(b);
    expect(b.textContent).toBe("Run");
    fireEvent.click(b);
    fireEvent.keyDown(document.body, { key: "a" });
    expect(b.textContent).toBe("Run");
    fireEvent.click(b);
    fireEvent.pointerDown(b);
    expect(b.textContent).toBe("Confirm");
    fireEvent.pointerDown(container.querySelector("pre")!);
    expect(b.textContent).toBe("Run");
    expect(ctx.calls).toEqual([]);
  });

  it("an armed button disarms when the agent stops waiting", () => {
    const ctx = fakeRun();
    const text = fence("bash", "npm test");
    const { container, rerender } = render(view(text, ctx));
    const b = runBtn(container)!;
    fireEvent.click(b);
    expect(b.textContent).toBe("Confirm");
    rerender(view(text, { ...ctx, state: "busy" }));
    expect(b.textContent).toBe("Run");
    expect(b.getAttribute("aria-disabled")).toBe("true");
    expect(runStatus(container)!.textContent).toBe("");
    fireEvent.click(b);
    expect(ctx.calls).toEqual([]);
  });

  it("a failed run shows its message, then clears", async () => {
    const ctx = fakeRun();
    const { container } = render(view(fence("bash", "npm test"), ctx));
    const b = runBtn(container)!;
    fireEvent.click(b);
    dwell();
    fireEvent.click(b);
    await finish(ctx, { ok: false, message: "The session is waiting for an answer" });
    const status = runStatus(container)!;
    expect(status.textContent).toBe("The session is waiting for an answer");
    expect(status.getAttribute("data-phase")).toBe("failed");
    expect(b.textContent).toBe("Run");
    expect(b.hasAttribute("aria-disabled")).toBe(false);
    pass(RUN_FAILED_MS);
    expect(status.textContent).toBe("");
  });

  it("a run that throws is a failure with the error's message", async () => {
    const value: ConvRunValue = { state: "ready", run: () => Promise.reject(new Error("offline")) };
    const { container } = render(view(fence("bash", "npm test"), value));
    const b = runBtn(container)!;
    fireEvent.click(b);
    dwell();
    await act(async () => {
      fireEvent.click(b);
      for (let i = 0; i < 8; i += 1) await Promise.resolve();
    });
    expect(runStatus(container)!.textContent).toBe("offline");
  });
});

// One gesture never both arms and confirms. A held key is fired here the way a browser delivers it:
// a keydown with `repeat` set, then the click it would cause, with `detail` 0.
describe("the confirm is a separate gesture", () => {
  const KEYS: Array<[string, string]> = [
    ["Enter", "Enter"],
    ["Space", " "],
  ];

  it.each(KEYS)("a held %s only arms, before the dwell and after it", (_name, key) => {
    const ctx = fakeRun();
    const { container } = render(view(fence("bash", "npm test"), ctx));
    const b = runBtn(container)!;
    b.focus();
    expect(fireEvent.keyDown(b, { key })).toBe(true);
    fireEvent.click(b, { detail: 0 });
    expect(b.textContent).toBe("Confirm");
    for (let i = 0; i < 40; i += 1) {
      pass(30);
      // The repeat is prevented on the button, so a browser makes no click of it.
      expect(fireEvent.keyDown(b, { key, repeat: true }), `repeat ${i}`).toBe(false);
      fireEvent.click(b, { detail: 0 });
    }
    // 1.2 s of repeats, well past the dwell: still armed, nothing sent.
    expect(40 * 30).toBeGreaterThan(CONFIRM_DWELL_MS);
    expect(b.textContent).toBe("Confirm");
    expect(ctx.calls).toEqual([]);
    // Released and pressed again, it is a second gesture.
    fireEvent.keyUp(b, { key });
    expect(fireEvent.keyDown(b, { key })).toBe(true);
    fireEvent.click(b, { detail: 0 });
    expect(ctx.calls).toEqual(["npm test"]);
  });

  it.each(KEYS)("a %s held when the focus arrives does not even arm", (_name, key) => {
    const ctx = fakeRun();
    const { container } = render(view(fence("bash", "npm test"), ctx));
    const b = runBtn(container)!;
    b.focus();
    for (let i = 0; i < 3; i += 1) {
      fireEvent.keyDown(b, { key, repeat: true });
      fireEvent.click(b, { detail: 0 });
    }
    expect(b.textContent).toBe("Run");
    // The first real press after that still only arms.
    fireEvent.keyUp(b, { key });
    fireEvent.keyDown(b, { key });
    fireEvent.click(b, { detail: 0 });
    expect(b.textContent).toBe("Confirm");
    expect(ctx.calls).toEqual([]);
  });

  it("a key held when the focus leaves does not leave the button dead", () => {
    const ctx = fakeRun();
    const { container } = render(view(fence("bash", "npm test"), ctx));
    const b = runBtn(container)!;
    fireEvent.keyDown(b, { key: "Enter", repeat: true });
    fireEvent.blur(b);
    fireEvent.click(b);
    expect(b.textContent).toBe("Confirm");
  });

  it("two clicks 100 ms apart only arm; the button stays armed", () => {
    const ctx = fakeRun();
    const { container } = render(view(fence("bash", "npm test"), ctx));
    const b = runBtn(container)!;
    fireEvent.click(b);
    pass(100);
    fireEvent.click(b);
    expect(ctx.calls).toEqual([]);
    expect(b.textContent).toBe("Confirm");
    expect(runStatus(container)!.textContent).toBe("!npm test");
    // Just short of the dwell is still too soon, and an early click does not start it over.
    pass(CONFIRM_DWELL_MS - 101);
    fireEvent.click(b);
    expect(ctx.calls).toEqual([]);
    pass(1);
    fireEvent.click(b);
    expect(ctx.calls).toEqual(["npm test"]);
    expect(CONFIRM_DWELL_MS).toBe(500);
  });

  it("two clicks 600 ms apart send exactly once", async () => {
    const ctx = fakeRun();
    const { container } = render(view(fence("bash", "npm test"), ctx));
    const b = runBtn(container)!;
    fireEvent.click(b);
    pass(600);
    fireEvent.click(b);
    expect(ctx.calls).toEqual(["npm test"]);
    fireEvent.click(b);
    await finish(ctx, { ok: true });
    expect(ctx.calls).toEqual(["npm test"]);
  });

  it("arming again starts the dwell over", () => {
    const ctx = fakeRun();
    const { container } = render(view(fence("bash", "npm test"), ctx));
    const b = runBtn(container)!;
    fireEvent.click(b);
    dwell();
    fireEvent.keyDown(b, { key: "Escape" });
    expect(b.textContent).toBe("Run");
    fireEvent.click(b);
    fireEvent.click(b);
    expect(b.textContent).toBe("Confirm");
    expect(ctx.calls).toEqual([]);
  });
});

describe("switched off", () => {
  it.each(["busy", "blocked", "unknown"] as const)("while the state is %s, with the reason as title", (state) => {
    const ctx = fakeRun(state);
    const { container } = render(view(fence("bash", "npm test"), ctx));
    const b = runBtn(container)!;
    expect(b.getAttribute("aria-disabled")).toBe("true");
    expect(b.getAttribute("title")).toBe(RUN_STATE_TITLE[state]);
    fireEvent.click(b);
    dwell();
    fireEvent.click(b);
    expect(b.textContent).toBe("Run");
    expect(runStatus(container)!.textContent).toBe("");
    expect(ctx.calls).toEqual([]);
  });

  it("the reasons are the documented sentences", () => {
    expect(RUN_STATE_TITLE).toEqual({
      busy: "The agent is working",
      blocked: "The agent is waiting for an answer",
      unknown: "Run needs a terminal bound to this session",
    });
    expect(RUN_REFUSAL_TITLE.multiline).toBe("Run takes one command line");
    expect(RUN_REFUSAL_TITLE["too-long"]).toBe("Command too long");
  });

  it("a multi-line block and a too long command are not runnable", () => {
    const ctx = fakeRun();
    const two = render(view(fence("bash", "cd app\nnpm test"), ctx));
    const b = runBtn(two.container)!;
    expect(b.getAttribute("aria-disabled")).toBe("true");
    expect(b.getAttribute("title")).toBe("Run takes one command line");
    fireEvent.click(b);
    dwell();
    fireEvent.click(b);
    expect(b.textContent).toBe("Run");
    two.unmount();
    const long = render(view(fence("bash", `echo ${"a".repeat(2000)}`), ctx));
    expect(runBtn(long.container)!.getAttribute("aria-disabled")).toBe("true");
    expect(runBtn(long.container)!.getAttribute("title")).toBe("Command too long");
    expect(ctx.calls).toEqual([]);
  });

  it("the command's own reason wins over the agent's state", () => {
    const { container } = render(view(fence("bash", "cd app\nnpm test"), fakeRun("busy")));
    expect(runBtn(container)!.getAttribute("title")).toBe("Run takes one command line");
  });
});

describe("in the list", () => {
  const OPEN: KindStates = { mine: "open", claude: "open", thinking: "open", shell: "open", tools: "open" };
  const thought = "I could clean first:\n\n```bash\nmake clean\n```";
  const think: Item = { item: "Thinking", empty: false, len: thought.length, text: thought };
  const turns = [
    mkTurn(0, { items: [{ item: "Prose", text: "how do I run the tests" }] }),
    mkTurn(1, { role: "assistant", items: [think, { item: "Prose", text: fence("bash", "npm test") }] }),
  ];

  function list(
    value: ConvRunValue | null,
    provisional: string | null = null,
    over: { onAtEnd?: (at: boolean) => void; followKey?: string } = {},
  ): ReactElement {
    const g = groupTurns(turns);
    return (
      <ConvRunContext.Provider value={value}>
        <ConvProvisionalContext.Provider value={provisional}>
          <ConvHighlightContext.Provider value={NO_HIGHLIGHT}>
            <ConvViewList
              blocks={g.blocks}
              hiddenSubagent={0}
              visibleCount={turns.length}
              total={turns.length}
              canLoadOlder={false}
              loadingOlder={false}
              onLoadOlder={() => undefined}
              states={OPEN}
              linkCtx={EMPTY_CTX}
              presumed={false}
              place={null}
              onPlace={() => undefined}
              onAtEnd={() => undefined}
              foldWork={false}
              {...over}
            />
          </ConvHighlightContext.Provider>
        </ConvProvisionalContext.Provider>
      </ConvRunContext.Provider>
    );
  }

  const codeOf = (b: Element): string | null | undefined => b.closest('[data-testid="convmd-codebox"]')?.querySelector("pre")?.textContent;

  it("an answer's block has Run and a thinking row's block has none", () => {
    const { container } = render(list(fakeRun()));
    const boxes = [...container.querySelectorAll('[data-testid="convmd-codebox"]')];
    expect(boxes.map((b) => b.querySelector("pre")?.textContent)).toEqual(["make clean", "npm test"]);
    const runs = [...container.querySelectorAll('[data-testid="convmd-run"]')];
    expect(runs.map(codeOf)).toEqual(["npm test"]);
    expect(boxes[0].hasAttribute("data-run")).toBe(false);
    expect(boxes[0].querySelector('[data-testid="convmd-run-status"]')).toBeNull();
  });

  it("Run here is not offered in a thinking row either", () => {
    const { container } = render(list({ ...fakeRun(), exec: fakeExec() }));
    const boxes = [...container.querySelectorAll('[data-testid="convmd-codebox"]')];
    expect(boxes.map((b) => b.querySelector("pre")?.textContent)).toEqual(["make clean", "npm test"]);
    expect([...container.querySelectorAll('[data-testid="convmd-exec"]')].map(codeOf)).toEqual(["npm test"]);
    expect(boxes[0].querySelector('[data-testid="convmd-exec-result"]')).toBeNull();
  });

  it("the turn in progress has none, and without a context neither row has one", () => {
    const prov = render(list(fakeRun(), turns[1].id));
    expect(prov.container.querySelectorAll('[data-testid="convmd-codebox"]').length).toBe(2);
    expect(runBtn(prov.container)).toBeNull();
    prov.unmount();
    const bare = render(list(null));
    expect(bare.container.querySelectorAll('[data-testid="convmd-codebox"]').length).toBe(2);
    expect(runBtn(bare.container)).toBeNull();
  });

  describe("at its end", () => {
    // jsdom has no layout: the scroller's height is set by hand, its offset is clamped as in a browser.
    const VIEW_H = 300;
    const NAMES = ["clientHeight", "scrollHeight", "scrollTop"] as const;
    const orig = NAMES.map((n) => [n, Object.getOwnPropertyDescriptor(Element.prototype, n)] as const);
    let height = 1000;
    let top = 0;
    /** The height of a line of chrome above the list; the list has the rest. */
    let chrome = 0;
    let observers: Array<() => void> = [];
    const offsetTop = Object.getOwnPropertyDescriptor(HTMLElement.prototype, "offsetTop")!;
    const atEnd = vi.fn();
    const isScroller = (e: Element): boolean => e.getAttribute("data-testid") === "convview-scroll";
    beforeEach(() => {
      vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "requestAnimationFrame", "cancelAnimationFrame"] });
      height = 1000;
      top = 0;
      chrome = 0;
      observers = [];
      vi.stubGlobal(
        "ResizeObserver",
        class {
          constructor(private readonly cb: () => void) {}
          observe(el: Element): void {
            if (isScroller(el)) observers.push(this.cb);
          }
          unobserve(): void {}
          disconnect(): void {}
        },
      );
      atEnd.mockReset();
      const def = (name: (typeof NAMES)[number], get: () => number): void => {
        Object.defineProperty(Element.prototype, name, {
          configurable: true,
          get(this: Element) {
            return isScroller(this) ? get() : 0;
          },
          set(this: Element, v: number) {
            if (name === "scrollTop" && isScroller(this)) top = Math.max(0, Math.min(v, height - (VIEW_H - chrome)));
          },
        });
      };
      Object.defineProperty(HTMLElement.prototype, "offsetTop", {
        configurable: true,
        get(this: HTMLElement) {
          return isScroller(this) ? chrome : 0;
        },
      });
      def("clientHeight", () => VIEW_H - chrome);
      def("scrollHeight", () => height);
      def("scrollTop", () => top);
    });
    afterEach(() => {
      cleanup();
      for (const [n, d] of orig) if (d) Object.defineProperty(Element.prototype, n, d);
      Object.defineProperty(HTMLElement.prototype, "offsetTop", offsetTop);
      vi.unstubAllGlobals();
    });
    const scroller = (c: HTMLElement): HTMLElement => c.querySelector<HTMLElement>('[data-testid="convview-scroll"]')!;
    /**
     * The banner above the list goes. A browser takes a list that is taller now back to its end before an
     * observer hears of it, and fires a scroll event only when the offset changed.
     */
    function dropChrome(c: HTMLElement): void {
      const before = top;
      chrome = 0;
      top = Math.max(0, Math.min(top, height - VIEW_H));
      act(() => {
        for (const cb of observers) cb();
      });
      if (top !== before) fireEvent.scroll(scroller(c));
    }

    const frames = (): void => pass(100);
    const exec = fakeExec();
    /** The list after a poll of the live tail, with what the block's command has to show. */
    const polled = (n: number, entries: ConvExecValue["entries"] = exec.entries): ReactElement =>
      list({ ...fakeRun(), exec: { ...exec, entries } }, null, { onAtEnd: atEnd, followKey: `poll ${n}` });
    const DONE: ConvExecEntry = {
      k: "done",
      shell: "bash",
      reply: { state: "exited", exit_code: 0, signal: null, output: "ok\n", truncated: false, duration_ms: 12 },
    };

    it("the output of Run here that lands under the fold is reported, and the next poll does not scroll past it", () => {
      const { rerender } = render(polled(1));
      frames();
      expect(top).toBe(700);
      expect(atEnd.mock.calls).toEqual([[true]]);
      height = 1200;
      rerender(polled(1, new Map([[`${turns[1].id}\nbash\nnpm test`, DONE]])));
      frames();
      expect(atEnd).toHaveBeenLastCalledWith(false);
      rerender(polled(2, new Map([[`${turns[1].id}\nbash\nnpm test`, DONE]])));
      frames();
      expect(top).toBe(700);
    });

    it("anything else that grows the list does not stop the following", () => {
      const { rerender } = render(polled(1));
      frames();
      height = 1200;
      rerender(polled(1));
      frames();
      expect(atEnd.mock.calls).toEqual([[true]]);
      rerender(polled(2));
      frames();
      expect(top).toBe(900);
    });

    it.each(["convmd-run", "convmd-exec"])("an armed %s keeps its place while turns arrive; disarmed, the list follows again", (id) => {
      const { container, rerender } = render(polled(1));
      frames();
      fireEvent.click(container.querySelector(`[data-testid="${id}"]`)!);
      height = 1040;
      frames();
      expect(atEnd).toHaveBeenLastCalledWith(false);
      height = 1200;
      rerender(polled(2));
      frames();
      expect(container.querySelector(`[data-testid="${id}"]`)!.textContent).toBe("Confirm");
      expect(top).toBe(700);
      height = 1160;
      fireEvent.keyDown(document.body, { key: "Escape" });
      frames();
      expect(top).toBe(860);
      expect(atEnd).toHaveBeenLastCalledWith(true);
    });

    it("a reader who scrolls up while a button is armed is not taken back to the end", () => {
      const { container } = render(polled(1));
      frames();
      fireEvent.click(hereBtn(container)!);
      height = 1040;
      top = 200;
      fireEvent.scroll(scroller(container));
      frames();
      height = 1000;
      fireEvent.keyDown(document.body, { key: "Escape" });
      frames();
      expect(top).toBe(200);
    });

    it("the banner that goes while a button is armed moves the list, and does not stop the following", () => {
      chrome = 30;
      const { container, rerender } = render(polled(1));
      frames();
      expect(top).toBe(730);
      fireEvent.click(hereBtn(container)!);
      height = 1040;
      frames();
      dropChrome(container);
      expect(top).toBe(700);
      frames();
      height = 1200;
      rerender(polled(2));
      frames();
      expect(top).toBe(700);
      height = 1160;
      fireEvent.keyDown(document.body, { key: "Escape" });
      frames();
      expect(top).toBe(860);
    });

    it.each([
      ["at its end", 730],
      ["just above its end", 720],
      ["far from its end", 400],
    ])("the banner that goes leaves the text of a held list where it is on the screen: %s", (_where, at) => {
      chrome = 30;
      const { container } = render(polled(1));
      frames();
      fireEvent.click(hereBtn(container)!);
      top = at;
      fireEvent.scroll(scroller(container));
      frames();
      dropChrome(container);
      expect(top).toBe(at - 30);
      frames();
      expect(top).toBe(at - 30);
    });

    it("a write of the list that moved nothing does not swallow the reader's next scroll", () => {
      chrome = 30;
      height = 270;
      const { container } = render(polled(1));
      frames();
      fireEvent.click(hereBtn(container)!);
      height = 310;
      // The list is at its top: there is nothing to take back, and no event.
      dropChrome(container);
      expect(top).toBe(0);
      height = 800;
      top = 100;
      fireEvent.scroll(scroller(container));
      frames();
      fireEvent.keyDown(document.body, { key: "Escape" });
      frames();
      expect(top).toBe(100);
    });
  });
});

describe("useConvRunHost", () => {
  const host = (harness: string, state: ConvRunState = "ready") => renderHook(() => useConvRunHost({ termId: "term1", harness, state })).result;

  it("offers nothing under a harness that does not run a `!` line as a shell command", () => {
    for (const harness of ["codex", "grok", "opencode", ""]) expect(host(harness).current, harness).toBeNull();
    expect(host("claude").current?.state).toBe("ready");
    expect(host("omp", "busy").current?.state).toBe("busy");
  });

  it("types `!` + the command and presses Enter in one drive call", async () => {
    h.sendText.mockResolvedValue({ kind: "sent" });
    const value = host("omp").current!;
    await expect(value.run("npm test")).resolves.toEqual({ ok: true });
    expect(h.sendText).toHaveBeenCalledTimes(1);
    const [drive, text, opts] = h.sendText.mock.calls[0] as [{ termId: string; harness: string; viewer: string | null }, string, { enter: boolean }];
    expect(drive.termId).toBe("term1");
    expect(drive.harness).toBe("omp");
    expect(drive.viewer).toBeNull();
    expect(text).toBe("!npm test");
    expect(opts).toEqual({ enter: true });
  });

  it("a refused Enter and a refused request are messages, not throws", async () => {
    const value = host("claude").current!;
    h.sendText.mockResolvedValueOnce({ kind: "pasted-not-sent", detail: "the session is waiting for an answer", conflict: true });
    await expect(value.run("npm test")).resolves.toEqual({
      ok: false,
      message: "Typed, but Enter was not sent: the session is waiting for an answer",
    });
    h.sendText.mockRejectedValueOnce(new DriveError(409, "urn:kb:errors:terminal-conflict", "the pane is gone"));
    await expect(value.run("npm test")).resolves.toEqual({ ok: false, message: "the pane is gone" });
    h.sendText.mockRejectedValueOnce(new Error("network down"));
    await expect(value.run("npm test")).resolves.toEqual({ ok: false, message: "network down" });
  });

  it.each(["busy", "blocked", "unknown"] as const)("sends nothing while the state is %s", async (state) => {
    const value = host("claude", state).current!;
    await expect(value.run("npm test")).resolves.toEqual({ ok: false, message: RUN_STATE_TITLE[state] });
    expect(h.sendText).not.toHaveBeenCalled();
  });

  it("offers Run here only when the daemon says `terminal.exec`, then under every harness", async () => {
    // Off, absent (a daemon from before the field) and an identity without the terminal block.
    for (const identity of [null, { terminal_admitted: true }, { terminal: { enabled: true, files: null } }, { terminal: { enabled: true, files: null, exec: false } }]) {
      h.identity = identity;
      expect(host("codex").current).toBeNull();
      expect(host("claude").current?.exec).toBeNull();
      expect(host("claude").current?.agentShell).toBe(true);
    }
    h.identity = { terminal: { enabled: true, files: null, exec: true } };
    for (const harness of ["codex", "grok", "opencode", ""]) {
      const value = host(harness, "busy").current!;
      expect(value.agentShell, harness).toBe(false);
      expect(value.exec, harness).not.toBeNull();
      // No shell escape: a `!` line would reach the agent as a prompt, so nothing is typed.
      await expect(value.run("npm test")).resolves.toEqual({ ok: false, message: RUN_FAILED_TEXT });
    }
    expect(h.sendText).not.toHaveBeenCalled();
    const both = host("omp").current!;
    expect(both.agentShell).toBe(true);
    expect(both.exec).not.toBeNull();
  });
});
