// @vitest-environment jsdom
// EXEC - "Run here" of a shell code block: offered only when the daemon says so, whatever the
// harness and the agent's state; two steps before one POST to the terminal's exec route; never
// armed together with Run; both actions switched off while it runs; and the outcome under the
// block, its output as text. The request is the real one over a stubbed fetch. Everything here is
// invented.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render } from "@testing-library/react";
import type { ReactElement } from "react";
import type { TermExecReply } from "../../api/generated/TermExecReply";
import { TERM_EXEC_DISABLED_TYPE } from "../../api/termExec";
import type * as ArtifactHost from "../../hooks/useArtifactHost";
import type * as DriveApi from "../phone/driveApi";
import {
  CONFIRM_DWELL_MS,
  EXEC_BUSY_TEXT,
  EXEC_CONFIRM_TITLE,
  EXEC_COPY_LABEL,
  EXEC_DISABLED_TEXT,
  EXEC_DISMISS_LABEL,
  EXEC_FAILED_TEXT,
  EXEC_NO_OUTPUT_TEXT,
  EXEC_OUTPUT_LABEL,
  EXEC_RUNNER_OLD_TEXT,
  EXEC_RUNNING_TEXT,
  EXEC_RUNNING_TITLE,
  EXEC_TITLE,
  EXEC_TOO_LONG_TITLE,
  EXEC_TRUNCATED_TEXT,
  execShell,
  execTooLong,
  execWhereText,
} from "./ConvExec";
import { ConvPhoneContext } from "./ConvIcon";
import { __resetConvMarkdownCache, ConvMarkdown } from "./ConvMarkdown";
import { ConvRunContext, RUN_ARM_MS, RUN_REFUSAL_TITLE, RUN_STATE_TITLE, RUN_TITLE, useConvRunHost, type ConvRunState } from "./ConvRun";
import { EMPTY_CTX } from "./convLinks";
import { ConvProvisionalContext } from "./tailContext";

const h = vi.hoisted(() => ({ identity: null as unknown, sendText: vi.fn() }));
vi.mock("../../hooks/useArtifactHost", async (orig) => ({ ...(await orig<typeof ArtifactHost>()), useIdentity: () => h.identity }));
// Run's one write to the terminal; here it only has to stay silent.
vi.mock("../phone/driveApi", async (orig) => ({ ...(await orig<typeof DriveApi>()), sendText: h.sendText }));

const EXEC_ON = { terminal_admitted: true, terminal: { enabled: true, files: null, exec: true } };
const TURN = "t-000000000001";
const KEY = `${TURN}:0`;
const FENCE = "```";
const fence = (lang: string, body: string): string => `Try this:\n\n${FENCE}${lang}\n${body}\n${FENCE}`;
const BASH = fence("bash", "npm test");

interface HostProps {
  text?: string;
  harness?: string;
  state?: ConvRunState;
  show?: boolean;
  phone?: boolean;
  provisional?: string | null;
}

/** The view's host as the panel and the phone build it: the real run host around the Markdown. */
function Host({ text = BASH, harness = "claude", state = "ready", show = true, phone = false, provisional = null }: HostProps): ReactElement {
  const value = useConvRunHost({ termId: "term1", harness, state });
  return (
    <ConvRunContext.Provider value={value}>
      <ConvProvisionalContext.Provider value={provisional}>
        <ConvPhoneContext.Provider value={phone}>
          <div className="kb-convview" {...(phone ? { "data-phone": "" } : {})}>
            {show ? <ConvMarkdown text={text} ctx={EMPTY_CTX} hitKey={KEY} /> : null}
          </div>
        </ConvPhoneContext.Provider>
      </ConvProvisionalContext.Provider>
    </ConvRunContext.Provider>
  );
}

const q = <T extends HTMLElement = HTMLElement>(root: ParentNode, id: string): T | null => root.querySelector<T>(`[data-testid="${id}"]`);
const execBtn = (root: ParentNode): HTMLButtonElement | null => q<HTMLButtonElement>(root, "convmd-exec");
const runBtn = (root: ParentNode): HTMLButtonElement | null => q<HTMLButtonElement>(root, "convmd-run");
const boxTags = (root: ParentNode): string[] => [...q(root, "convmd-codebox")!.children].map((c) => c.tagName);

// ----- the stubbed route -----

interface Call {
  url: string;
  init: RequestInit;
}

let calls: Call[] = [];
let settle: (r: Response) => void = () => undefined;
let fail: (e: unknown) => void = () => undefined;

/** As much of a `Response` as the request reads; it settles in microtasks only. */
function response(status: number, body: unknown, statusText = ""): Response {
  return { ok: status >= 200 && status < 300, status, statusText, json: async () => body } as unknown as Response;
}

const done = (over: Partial<TermExecReply> = {}): TermExecReply => ({
  state: "exited",
  exit_code: 0,
  signal: null,
  output: "ok\n",
  truncated: false,
  duration_ms: 12,
  ...over,
});

const bodyOf = (c: Call): Record<string, unknown> => JSON.parse(String(c.init.body)) as Record<string, unknown>;

async function flush(): Promise<void> {
  for (let i = 0; i < 24; i += 1) await Promise.resolve();
}

async function answer(r: Response): Promise<void> {
  await act(async () => {
    settle(r);
    await flush();
  });
}

const pass = (ms: number): void => {
  act(() => {
    vi.advanceTimersByTime(ms);
  });
};

/** Long enough after the arm for a click to be a confirm. */
const dwell = (): void => pass(CONFIRM_DWELL_MS);

/** Both clicks: arm, then confirm once the dwell has passed. */
function runHere(root: ParentNode): HTMLButtonElement {
  const b = execBtn(root)!;
  fireEvent.click(b);
  dwell();
  fireEvent.click(b);
  return b;
}

beforeEach(() => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "setInterval", "clearInterval", "Date"] });
  __resetConvMarkdownCache();
  h.identity = EXEC_ON;
  h.sendText.mockReset();
  calls = [];
  vi.stubGlobal(
    "fetch",
    vi.fn((url: string, init: RequestInit) => {
      calls.push({ url, init });
      return new Promise<Response>((resolve, reject) => {
        settle = resolve;
        fail = reject;
      });
    }),
  );
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

describe("where Run here is offered", () => {
  it("is hidden when the daemon does not say `terminal.exec`, and the block is what it was", () => {
    const off: unknown[] = [null, { terminal_admitted: true }, { terminal: { enabled: true, files: null } }, { terminal: { enabled: true, files: null, exec: false } }];
    for (const identity of off) {
      h.identity = identity;
      const claude = render(<Host />);
      expect(execBtn(claude.container)).toBeNull();
      expect(q(claude.container, "convmd-exec-note")).toBeNull();
      expect(q(claude.container, "convmd-exec-result")).toBeNull();
      expect(runBtn(claude.container)).not.toBeNull();
      expect(boxTags(claude.container)).toEqual(["DIV", "DIV", "PRE"]);
      claude.unmount();
      // A harness without the agent shell escape has no context at all, as before.
      const codex = render(<Host harness="codex" />);
      expect(execBtn(codex.container)).toBeNull();
      expect(runBtn(codex.container)).toBeNull();
      expect(boxTags(codex.container)).toEqual(["DIV", "PRE"]);
      expect(q(codex.container, "convmd-codebox")!.hasAttribute("data-run")).toBe(false);
      codex.unmount();
    }
  });

  it("is shown when it does: after Run and before Copy, with its note under the head and its result under the code", () => {
    const { container } = render(<Host />);
    const run = runBtn(container)!;
    const here = execBtn(container)!;
    const copy = q(container, "convmd-copy")!;
    expect(here.tagName).toBe("BUTTON");
    expect(here.textContent).toBe("Run here");
    expect(here.getAttribute("aria-label")).toBe("Run here");
    expect(here.getAttribute("title")).toBe(EXEC_TITLE);
    expect(here.hasAttribute("aria-disabled")).toBe(false);
    expect(here.querySelector("svg")?.getAttribute("aria-hidden")).toBe("true");
    expect(run.compareDocumentPosition(here) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(here.compareDocumentPosition(copy) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(here.parentElement).toBe(copy.parentElement);
    const box = q(container, "convmd-codebox")!;
    expect(boxTags(container)).toEqual(["DIV", "DIV", "DIV", "PRE", "DIV"]);
    const note = q(container, "convmd-exec-note")!;
    expect(box.children[2]).toBe(note);
    expect(note.getAttribute("role")).toBe("status");
    expect(note.textContent).toBe("");
    const result = q(container, "convmd-exec-result")!;
    expect(box.children[4]).toBe(result);
    expect(result.getAttribute("data-state")).toBe("none");
    // The outcome is announced politely; the region is there before it has anything to say.
    const status = q(container, "convmd-exec-status")!;
    expect(status.getAttribute("aria-live")).toBe("polite");
    expect(status.textContent).toBe("");
    expect(q(container, "convmd-exec-output")).toBeNull();
    expect(q(container, "convmd-exec-copy")).toBeNull();
    expect(q(container, "convmd-exec-dismiss")).toBeNull();
  });

  it("is shown under a harness without the agent shell escape, where Run is not", () => {
    for (const harness of ["codex", "grok", "opencode"]) {
      const r = render(<Host harness={harness} />);
      expect(runBtn(r.container), harness).toBeNull();
      expect(q(r.container, "convmd-run-status"), harness).toBeNull();
      expect(execBtn(r.container)?.hasAttribute("aria-disabled"), harness).toBe(false);
      expect(boxTags(r.container), harness).toEqual(["DIV", "DIV", "PRE", "DIV"]);
      expect(q(r.container, "convmd-codebox")!.hasAttribute("data-run"), harness).toBe(true);
      r.unmount();
    }
  });

  it.each(["busy", "blocked", "unknown"] as const)("is not switched off while the agent's state is %s, where Run is", (state) => {
    const { container } = render(<Host state={state} />);
    expect(runBtn(container)!.getAttribute("aria-disabled")).toBe("true");
    expect(runBtn(container)!.getAttribute("title")).toBe(RUN_STATE_TITLE[state]);
    expect(execBtn(container)!.hasAttribute("aria-disabled")).toBe(false);
    runHere(container);
    expect(calls).toHaveLength(1);
    expect(h.sendText).not.toHaveBeenCalled();
  });

  it("is offered for the shell languages only, and never in the turn that is still being written", () => {
    for (const lang of ["sh", "shell", "bash", "zsh", "ZSH"]) {
      const r = render(<Host text={fence(lang, "npm test")} />);
      expect(execBtn(r.container), lang).not.toBeNull();
      r.unmount();
    }
    for (const lang of ["python", "text", "", "console"]) {
      const r = render(<Host text={fence(lang, "npm test")} harness="codex" />);
      expect(execBtn(r.container), lang).toBeNull();
      expect(boxTags(r.container), lang).toEqual(["DIV", "PRE"]);
      r.unmount();
    }
    const { container, rerender } = render(<Host provisional={TURN} />);
    expect(execBtn(container)).toBeNull();
    expect(q(container, "convmd-exec-result")).toBeNull();
    rerender(<Host provisional={null} />);
    expect(execBtn(container)).not.toBeNull();
  });

  it("a block without one command line is switched off, with the reason as title", () => {
    const { container } = render(<Host text={fence("bash", "cd app\nnpm test")} />);
    const here = execBtn(container)!;
    expect(here.getAttribute("aria-disabled")).toBe("true");
    expect(here.getAttribute("title")).toBe(RUN_REFUSAL_TITLE.multiline);
    fireEvent.click(here);
    dwell();
    fireEvent.click(here);
    expect(here.textContent).toBe("Run here");
    expect(q(container, "convmd-exec-note")!.textContent).toBe("");
    expect(calls).toEqual([]);
  });

  it("a command over the route's 2000 bytes is switched off, even where Run still takes it", () => {
    // 1100 two-byte letters: under Run's 2000 characters, over the route's 2000 bytes.
    const { container } = render(<Host text={fence("bash", `echo ${"\u00e9".repeat(1100)}`)} />);
    expect(runBtn(container)!.hasAttribute("aria-disabled")).toBe(false);
    const here = execBtn(container)!;
    expect(here.getAttribute("aria-disabled")).toBe("true");
    expect(here.getAttribute("title")).toBe(EXEC_TOO_LONG_TITLE);
    fireEvent.click(here);
    dwell();
    fireEvent.click(here);
    expect(calls).toEqual([]);
    expect(execTooLong("a".repeat(2000))).toBe(false);
    expect(execTooLong("a".repeat(2001))).toBe(true);
    expect(execTooLong("\u00e9".repeat(1000))).toBe(false);
    expect(execTooLong("\u00e9".repeat(1001))).toBe(true);
  });

  it("on the phone it is the same control, on the classes that carry the touch size", async () => {
    const { container } = render(<Host phone />);
    const here = execBtn(container)!;
    expect(here.classList.contains("kb-cvmd__run")).toBe(true);
    expect(here.querySelector("svg")?.getAttribute("width")).toBe("20");
    runHere(container);
    await answer(response(200, done()));
    expect(q(container, "convmd-exec-copy")!.classList.contains("kb-cvmd__copy")).toBe(true);
    expect(q(container, "convmd-exec-dismiss")!.classList.contains("kb-cvmd__copy")).toBe(true);
    expect(q(container, "convmd-exec-dismiss")!.querySelector("svg")?.getAttribute("width")).toBe("20");
  });
});

describe("two steps", () => {
  it("the first click arms and shows the command and where it runs; the second sends one POST", () => {
    const { container } = render(<Host />);
    const here = execBtn(container)!;
    const note = q(container, "convmd-exec-note")!;
    fireEvent.click(here);
    expect(calls).toEqual([]);
    expect(here.textContent).toBe("Confirm");
    expect(here.getAttribute("aria-label")).toBe("Confirm: run here");
    expect(here.getAttribute("title")).toBe(EXEC_CONFIRM_TITLE);
    expect(here.hasAttribute("data-armed")).toBe(true);
    expect(here.hasAttribute("aria-disabled")).toBe(false);
    expect([...note.children].map((c) => c.textContent)).toEqual(["npm test", execWhereText("bash")]);
    expect(execWhereText("bash")).toBe("Runs with bash on the terminal's machine, in the terminal's folder. The agent does not see it.");
    dwell();
    fireEvent.click(here);
    expect(calls).toHaveLength(1);
    expect(calls[0].url).toBe("/api/terms/term1/exec");
    expect(calls[0].init.method).toBe("POST");
    const headers = calls[0].init.headers as Record<string, string>;
    expect(headers["X-Kb-Intent"]).toBe("terminal");
    expect(headers["Content-Type"]).toBe("application/json");
    expect(bodyOf(calls[0])).toEqual({ command: "npm test", shell: "bash" });
    // Nothing was typed into the agent.
    expect(h.sendText).not.toHaveBeenCalled();
  });

  it("maps the block's language to the request's shell", () => {
    const want: Array<[string, string]> = [
      ["sh", "sh"],
      ["shell", "sh"],
      ["bash", "bash"],
      ["zsh", "zsh"],
      ["Shell", "sh"],
      ["ZSH", "zsh"],
    ];
    for (const [lang, shell] of want) {
      expect(execShell(lang), lang).toBe(shell);
      calls = [];
      const r = render(<Host text={fence(lang, "npm test")} />);
      fireEvent.click(execBtn(r.container)!);
      expect(q(r.container, "convmd-exec-note")!.textContent, lang).toContain(`Runs with ${shell} on`);
      dwell();
      fireEvent.click(execBtn(r.container)!);
      expect(calls.map(bodyOf), lang).toEqual([{ command: "npm test", shell }]);
      r.unmount();
    }
  });

  it("sends the command the block holds, not its text: the prompt marker and the comment are gone", () => {
    const { container } = render(<Host text={fence("sh", "# the unit tests\n% make check \\\n  --quiet")} />);
    fireEvent.click(execBtn(container)!);
    expect(q(container, "convmd-exec-note")!.children[0].textContent).toBe("make check   --quiet");
    dwell();
    fireEvent.click(execBtn(container)!);
    expect(calls.map(bodyOf)).toEqual([{ command: "make check   --quiet", shell: "sh" }]);
  });

  it("a double click only arms, however slow its second click is", () => {
    const { container } = render(<Host />);
    const here = execBtn(container)!;
    fireEvent.click(here, { detail: 1 });
    fireEvent.click(here, { detail: 2 });
    expect(calls).toEqual([]);
    expect(here.textContent).toBe("Confirm");
    // A system with a long double-click time: the second click of the pair lands after the dwell.
    dwell();
    fireEvent.click(here, { detail: 2 });
    expect(calls).toEqual([]);
    expect(here.textContent).toBe("Confirm");
    fireEvent.click(here, { detail: 1 });
    expect(calls).toHaveLength(1);
  });

  it("Escape disarms, and on the button it is not also the view's Escape", () => {
    const seen: string[] = [];
    const { container } = render(
      <div onKeyDown={(e) => seen.push(e.key)}>
        <Host />
      </div>,
    );
    const here = execBtn(container)!;
    fireEvent.click(here);
    fireEvent.keyDown(here, { key: "Escape" });
    expect(here.textContent).toBe("Run here");
    expect(q(container, "convmd-exec-note")!.textContent).toBe("");
    expect(seen).toEqual([]);
    // The next click arms again; it does not send.
    fireEvent.click(here);
    expect(here.textContent).toBe("Confirm");
    expect(calls).toEqual([]);
  });

  // The terminal reads its keys in the capture phase of its own textarea, as xterm does.
  function withTerminal(): { container: HTMLElement; terminal: HTMLElement; agent: string[]; view: string[] } {
    const agent: string[] = [];
    const view: string[] = [];
    const { container } = render(
      <div>
        <div onKeyDown={(e) => view.push(e.key)}>
          <Host />
        </div>
        <textarea data-testid="terminal" />
      </div>,
    );
    const terminal = q(container, "terminal")!;
    terminal.addEventListener("keydown", (e) => agent.push(e.key), true);
    return { container, terminal, agent, view };
  }
  const ACTIONS = ["convmd-run", "convmd-exec"];

  it.each(ACTIONS)("the Escape that disarms %s is not sent to the agent when the keyboard is in the terminal; the next one is", (id) => {
    const { container, terminal, agent } = withTerminal();
    const b = q(container, id)!;
    terminal.focus();
    fireEvent.click(b);
    expect(b.textContent).toBe("Confirm");
    expect(fireEvent.keyDown(terminal, { key: "Escape" })).toBe(false);
    expect(b.textContent).not.toBe("Confirm");
    // Held down, it is still the same Escape.
    expect(fireEvent.keyDown(terminal, { key: "Escape", repeat: true })).toBe(false);
    fireEvent.keyUp(terminal, { key: "Escape" });
    expect(agent).toEqual([]);
    expect(fireEvent.keyDown(terminal, { key: "Escape" })).toBe(true);
    expect(fireEvent.keyDown(terminal, { key: "Escape", repeat: true })).toBe(true);
    expect(agent).toEqual(["Escape", "Escape"]);
  });

  it.each(ACTIONS)("the Escape that disarms %s from the button is not the view's; the next one is", (id) => {
    const { container, agent, view } = withTerminal();
    const b = q(container, id)!;
    b.focus();
    fireEvent.click(b);
    expect(fireEvent.keyDown(b, { key: "Escape" })).toBe(false);
    fireEvent.keyUp(b, { key: "Escape" });
    expect(b.textContent).not.toBe("Confirm");
    expect(view).toEqual([]);
    expect(fireEvent.keyDown(b, { key: "Escape" })).toBe(true);
    expect(view).toEqual(["Escape"]);
    expect(agent).toEqual([]);
  });

  it("with nothing armed no Escape is touched, also after a button disarmed by itself", () => {
    const { container, terminal, agent } = withTerminal();
    expect(fireEvent.keyDown(terminal, { key: "Escape" })).toBe(true);
    fireEvent.click(execBtn(container)!);
    pass(RUN_ARM_MS);
    expect(fireEvent.keyDown(terminal, { key: "Escape" })).toBe(true);
    expect(agent).toEqual(["Escape", "Escape"]);
  });

  it("an Escape of an input method is left to it", () => {
    const { container, terminal, agent } = withTerminal();
    for (const composing of [{ isComposing: true }, { keyCode: 229 }]) {
      fireEvent.click(execBtn(container)!);
      expect(fireEvent.keyDown(terminal, { key: "Escape", ...composing })).toBe(true);
      expect(execBtn(container)!.textContent).toBe("Run here");
    }
    expect(agent).toEqual(["Escape", "Escape"]);
  });

  it("blur, another key, a press elsewhere and the timeout disarm; a key on the button does not", () => {
    const { container } = render(<Host />);
    const here = execBtn(container)!;
    fireEvent.click(here);
    fireEvent.keyDown(here, { key: "Enter" });
    expect(here.textContent).toBe("Confirm");
    fireEvent.blur(here);
    expect(here.textContent).toBe("Run here");
    fireEvent.click(here);
    fireEvent.keyDown(document.body, { key: "a" });
    expect(here.textContent).toBe("Run here");
    fireEvent.click(here);
    fireEvent.pointerDown(here);
    expect(here.textContent).toBe("Confirm");
    fireEvent.pointerDown(container.querySelector("pre")!);
    expect(here.textContent).toBe("Run here");
    fireEvent.click(here);
    pass(RUN_ARM_MS - 1);
    expect(here.textContent).toBe("Confirm");
    pass(1);
    expect(here.textContent).toBe("Run here");
    expect(calls).toEqual([]);
  });

  it("arming one action disarms the other: Run and Run here are never armed together", () => {
    const { container } = render(<Host />);
    const run = runBtn(container)!;
    const here = execBtn(container)!;
    fireEvent.click(run);
    expect(run.textContent).toBe("Confirm");
    fireEvent.click(here);
    expect(here.textContent).toBe("Confirm");
    expect(run.textContent).toBe("Run");
    expect(q(container, "convmd-run-status")!.textContent).toBe("");
    fireEvent.click(run);
    expect(run.textContent).toBe("Confirm");
    expect(here.textContent).toBe("Run here");
    expect(q(container, "convmd-exec-note")!.textContent).toBe("");
    expect(container.querySelectorAll("[data-armed]").length).toBe(1);
    // Two arming clicks are not a confirm of either.
    expect(calls).toEqual([]);
    expect(h.sendText).not.toHaveBeenCalled();
  });

  // One gesture never both arms and confirms. A held key is fired here the way a browser delivers
  // it: a keydown with `repeat` set, then the click it would cause, with `detail` 0.
  const KEYS: Array<[string, string]> = [
    ["Enter", "Enter"],
    ["Space", " "],
  ];

  it.each(KEYS)("a held %s only arms, before the dwell and after it", (_name, key) => {
    const { container } = render(<Host />);
    const here = execBtn(container)!;
    here.focus();
    expect(fireEvent.keyDown(here, { key })).toBe(true);
    fireEvent.click(here, { detail: 0 });
    expect(here.textContent).toBe("Confirm");
    for (let i = 0; i < 40; i += 1) {
      pass(30);
      // The repeat is prevented on the button, so a browser makes no click of it.
      expect(fireEvent.keyDown(here, { key, repeat: true }), `repeat ${i}`).toBe(false);
      fireEvent.click(here, { detail: 0 });
    }
    // 1.2 s of repeats, well past the dwell: still armed, nothing sent.
    expect(40 * 30).toBeGreaterThan(CONFIRM_DWELL_MS);
    expect(here.textContent).toBe("Confirm");
    expect(calls).toEqual([]);
    // Released and pressed again, it is a second gesture.
    fireEvent.keyUp(here, { key });
    expect(fireEvent.keyDown(here, { key })).toBe(true);
    fireEvent.click(here, { detail: 0 });
    expect(calls.map(bodyOf)).toEqual([{ command: "npm test", shell: "bash" }]);
  });

  it.each(KEYS)("a %s held when the focus arrives does not even arm", (_name, key) => {
    const { container } = render(<Host />);
    const here = execBtn(container)!;
    here.focus();
    for (let i = 0; i < 3; i += 1) {
      fireEvent.keyDown(here, { key, repeat: true });
      fireEvent.click(here, { detail: 0 });
    }
    expect(here.textContent).toBe("Run here");
    // The first real press after that still only arms.
    fireEvent.keyUp(here, { key });
    fireEvent.keyDown(here, { key });
    fireEvent.click(here, { detail: 0 });
    expect(here.textContent).toBe("Confirm");
    expect(calls).toEqual([]);
  });

  it("a key held when the focus leaves does not leave the button dead", () => {
    const { container } = render(<Host />);
    const here = execBtn(container)!;
    fireEvent.keyDown(here, { key: "Enter", repeat: true });
    fireEvent.blur(here);
    fireEvent.click(here);
    expect(here.textContent).toBe("Confirm");
  });

  it("two clicks 100 ms apart only arm; the button stays armed", () => {
    const { container } = render(<Host />);
    const here = execBtn(container)!;
    fireEvent.click(here);
    pass(100);
    fireEvent.click(here);
    expect(calls).toEqual([]);
    expect(here.textContent).toBe("Confirm");
    expect(q(container, "convmd-exec-note")!.children[0].textContent).toBe("npm test");
    // Just short of the dwell is still too soon, and an early click does not start it over.
    pass(CONFIRM_DWELL_MS - 101);
    fireEvent.click(here);
    expect(calls).toEqual([]);
    pass(1);
    fireEvent.click(here);
    expect(calls).toHaveLength(1);
    expect(CONFIRM_DWELL_MS).toBe(500);
  });

  it("two clicks 600 ms apart send exactly once", async () => {
    const { container } = render(<Host />);
    const here = execBtn(container)!;
    fireEvent.click(here);
    pass(600);
    fireEvent.click(here);
    expect(calls).toHaveLength(1);
    fireEvent.click(here);
    await answer(response(200, done()));
    expect(calls).toHaveLength(1);
  });

  it("arming again starts the dwell over, and so does arming after the other action", () => {
    const { container } = render(<Host />);
    const run = runBtn(container)!;
    const here = execBtn(container)!;
    fireEvent.click(here);
    dwell();
    fireEvent.keyDown(here, { key: "Escape" });
    expect(here.textContent).toBe("Run here");
    fireEvent.click(here);
    fireEvent.click(here);
    expect(here.textContent).toBe("Confirm");
    // Run armed long ago does not make a fresh arm of Run here ripe.
    fireEvent.click(run);
    dwell();
    fireEvent.click(here);
    fireEvent.click(here);
    expect(here.textContent).toBe("Confirm");
    expect(run.textContent).toBe("Run");
    expect(calls).toEqual([]);
    expect(h.sendText).not.toHaveBeenCalled();
  });

  it("the buttons do not take the focus on a mouse press", () => {
    const { container } = render(<Host />);
    expect(fireEvent.mouseDown(execBtn(container)!)).toBe(false);
  });
});

describe("while it runs", () => {
  it("both actions are switched off, the seconds count, and nothing more is sent", async () => {
    const { container } = render(<Host />);
    const run = runBtn(container)!;
    const here = runHere(container);
    expect(here.textContent).toBe("Running");
    expect(here.getAttribute("aria-label")).toBe("Running here");
    expect(here.getAttribute("aria-disabled")).toBe("true");
    expect(here.getAttribute("title")).toBe(EXEC_RUNNING_TITLE);
    expect(run.getAttribute("aria-disabled")).toBe("true");
    expect(run.getAttribute("title")).toBe(EXEC_RUNNING_TITLE);
    const note = q(container, "convmd-exec-note")!;
    const secs = q(container, "convmd-exec-secs")!;
    expect(note.textContent).toBe(`${EXEC_RUNNING_TEXT} 0 s`);
    // The count is not read out: it would speak every second.
    expect(secs.getAttribute("aria-hidden")).toBe("true");
    pass(3000);
    expect(secs.textContent).toBe(" 3 s");
    // No cancel, and no result controls yet.
    expect(q(container, "convmd-exec-dismiss")).toBeNull();
    expect(q(container, "convmd-exec-copy")).toBeNull();
    fireEvent.click(here);
    fireEvent.click(run);
    dwell();
    fireEvent.click(here);
    fireEvent.click(run);
    expect(calls).toHaveLength(1);
    expect(h.sendText).not.toHaveBeenCalled();
    expect(run.textContent).toBe("Run");
    await answer(response(200, done()));
    expect(note.textContent).toBe("");
    expect(here.textContent).toBe("Run here");
    expect(here.hasAttribute("aria-disabled")).toBe(false);
    expect(run.hasAttribute("aria-disabled")).toBe(false);
    expect(run.getAttribute("title")).toBe(RUN_TITLE);
  });

  it("a block the list unmounts finds its running command, and then its output, when it comes back", async () => {
    const { container, rerender } = render(<Host />);
    runHere(container);
    rerender(<Host show={false} />);
    expect(execBtn(container)).toBeNull();
    pass(2000);
    rerender(<Host />);
    expect(execBtn(container)!.getAttribute("aria-disabled")).toBe("true");
    expect(q(container, "convmd-exec-secs")!.textContent).toBe(" 2 s");
    rerender(<Host show={false} />);
    await answer(response(200, done({ output: "42 passed\n" })));
    rerender(<Host />);
    expect(q(container, "convmd-exec-status")!.textContent).toBe("exit 0 in 12 ms");
    expect(q(container, "convmd-exec-output")!.textContent).toBe("42 passed\n");
    expect(calls).toHaveLength(1);
  });
});

describe("the result", () => {
  const STATES: Array<[string, string, TermExecReply, string[]]> = [
    ["exit 0", "bash", done({ duration_ms: 420 }), ["exit 0 in 420 ms"]],
    ["another exit code", "bash", done({ exit_code: 3, duration_ms: 1500 }), ["exit 3 in 1.5 s"]],
    ["a signal", "bash", done({ state: "signaled", exit_code: null, signal: 9, duration_ms: 2000 }), ["killed by signal 9 after 2.0 s"]],
    ["a timeout", "bash", done({ state: "timed-out", exit_code: null, duration_ms: 30000 }), ["timed out after 30.0 s"]],
    ["a missing shell", "zsh", done({ state: "shell-not-found", exit_code: null, output: "", duration_ms: 0 }), ["zsh was not found on the terminal's machine."]],
    ["two commands already running", "bash", done({ state: "busy", exit_code: null, output: "", duration_ms: 0 }), [EXEC_BUSY_TEXT]],
    ["an old runner", "bash", done({ state: "runner-too-old", exit_code: null, output: "", duration_ms: 0 }), [EXEC_RUNNER_OLD_TEXT]],
  ];

  it.each(STATES)("%s has its line", async (_name, lang, reply, lines) => {
    const { container } = render(<Host text={fence(lang, "npm test")} />);
    runHere(container);
    await answer(response(200, reply));
    expect(q(container, "convmd-exec-result")!.getAttribute("data-state")).toBe(reply.state);
    expect([...q(container, "convmd-exec-status")!.children].map((c) => c.textContent)).toEqual(lines);
    const out = q(container, "convmd-exec-output");
    if (reply.output === "") expect(out).toBeNull();
    else expect(out!.textContent).toBe(reply.output);
    // Every outcome can be dismissed; only an output can be copied.
    expect(q(container, "convmd-exec-dismiss")).not.toBeNull();
    expect(q(container, "convmd-exec-copy") !== null).toBe(reply.output !== "");
  });

  it("the sentences are the documented ones", () => {
    expect(EXEC_BUSY_TEXT).toBe("Two commands are already running. Try again.");
    expect(EXEC_RUNNER_OLD_TEXT).toBe("The terminal runner on the machine needs an update.");
    expect(EXEC_TRUNCATED_TEXT).toBe("The output was cut at the server's limit.");
    expect(EXEC_DISABLED_TEXT).toBe("Run here is turned off on this daemon.");
  });

  it("the output is a text node in a scrollable pre: markup in it shows as written", async () => {
    const raw = '<b>bold</b> & <img src=x onerror="alert(1)">\n\u001b[31mred\u001b[0m\n';
    const { container } = render(<Host />);
    runHere(container);
    await answer(response(200, done({ output: raw })));
    const out = q(container, "convmd-exec-output")!;
    expect(out.tagName).toBe("PRE");
    expect(out.textContent).toBe(raw);
    expect(out.children.length).toBe(0);
    expect(out.childNodes.length).toBe(1);
    expect(out.childNodes[0].nodeType).toBe(Node.TEXT_NODE);
    expect(container.querySelector("b")).toBeNull();
    expect(container.querySelector("img")).toBeNull();
    // Reachable by keyboard and named, since it scrolls inside itself.
    expect(out.getAttribute("tabindex")).toBe("0");
    expect(out.getAttribute("aria-label")).toBe(EXEC_OUTPUT_LABEL);
  });

  it("a cut output says so, and an empty one says there was none", async () => {
    const cut = render(<Host />);
    runHere(cut.container);
    await answer(response(200, done({ output: "a\n".repeat(50), truncated: true, duration_ms: 900 })));
    expect([...q(cut.container, "convmd-exec-status")!.children].map((c) => c.textContent)).toEqual(["exit 0 in 900 ms", EXEC_TRUNCATED_TEXT]);
    cut.unmount();
    const empty = render(<Host />);
    runHere(empty.container);
    await answer(response(200, done({ output: "", exit_code: 1 })));
    expect([...q(empty.container, "convmd-exec-status")!.children].map((c) => c.textContent)).toEqual(["exit 1 in 12 ms", EXEC_NO_OUTPUT_TEXT]);
    expect(q(empty.container, "convmd-exec-output")).toBeNull();
  });

  it("Copy copies the output and says so for a moment", async () => {
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
    const { container } = render(<Host />);
    runHere(container);
    await answer(response(200, done({ output: "line one\nline two\n" })));
    const copy = q(container, "convmd-exec-copy")!;
    expect(copy.getAttribute("aria-label")).toBe(EXEC_COPY_LABEL);
    expect(fireEvent.mouseDown(copy)).toBe(false);
    const copied = q(container, "convmd-exec-copied")!;
    expect(copied.getAttribute("role")).toBe("status");
    expect(copied.textContent).toBe("");
    await act(async () => {
      fireEvent.click(copy);
      await flush();
    });
    expect(writeText).toHaveBeenCalledTimes(1);
    expect(writeText).toHaveBeenCalledWith("line one\nline two\n");
    expect(copied.textContent).toBe("Copied");
    pass(1500);
    expect(copied.textContent).toBe("");
  });

  it("Dismiss removes the result, and the block can run again", async () => {
    const { container } = render(<Host />);
    const here = runHere(container);
    await answer(response(200, done()));
    const dismiss = q<HTMLButtonElement>(container, "convmd-exec-dismiss")!;
    expect(dismiss.getAttribute("aria-label")).toBe(EXEC_DISMISS_LABEL);
    expect(fireEvent.mouseDown(dismiss)).toBe(false);
    // A keyboard user stands on Dismiss: the focus goes to Run here, not to the page.
    dismiss.focus();
    fireEvent.click(dismiss);
    expect(q(container, "convmd-exec-result")!.getAttribute("data-state")).toBe("none");
    expect(q(container, "convmd-exec-status")!.textContent).toBe("");
    expect(q(container, "convmd-exec-output")).toBeNull();
    expect(q(container, "convmd-exec-dismiss")).toBeNull();
    expect(document.activeElement).toBe(here);
    fireEvent.click(here);
    expect(here.textContent).toBe("Confirm");
    dwell();
    fireEvent.click(here);
    expect(calls).toHaveLength(2);
    // The second run is pending: there is no outcome line until it answers.
    expect(q(container, "convmd-exec-status")!.textContent).toBe("");
  });

  it("a daemon with the feature off answers 404: one plain line, no retry", async () => {
    const { container } = render(<Host />);
    const here = runHere(container);
    await answer(response(404, { type: TERM_EXEC_DISABLED_TYPE, title: "Not Found", detail: "terminal exec is disabled" }, "Not Found"));
    expect(q(container, "convmd-exec-result")!.getAttribute("data-state")).toBe("failed");
    expect([...q(container, "convmd-exec-status")!.children].map((c) => c.textContent)).toEqual([EXEC_DISABLED_TEXT]);
    expect(q(container, "convmd-exec-output")).toBeNull();
    expect(q(container, "convmd-exec-copy")).toBeNull();
    expect(q(container, "convmd-exec-dismiss")).not.toBeNull();
    expect(here.hasAttribute("aria-disabled")).toBe(false);
    pass(120_000);
    expect(calls).toHaveLength(1);
  });

  it("any other failure is one plain line too", async () => {
    const refused = render(<Host />);
    runHere(refused.container);
    await answer(response(400, { type: "urn:kb:errors:bad-request", title: "Bad Request", detail: "command must be one line" }, "Bad Request"));
    expect(q(refused.container, "convmd-exec-status")!.textContent).toBe(`${EXEC_FAILED_TEXT}: command must be one line`);
    refused.unmount();
    const offline = render(<Host />);
    runHere(offline.container);
    await act(async () => {
      fail(new Error("offline"));
      await flush();
    });
    expect(q(offline.container, "convmd-exec-result")!.getAttribute("data-state")).toBe("failed");
    expect(q(offline.container, "convmd-exec-status")!.textContent).toBe(`${EXEC_FAILED_TEXT}: offline`);
    expect(calls).toHaveLength(2);
  });
});
