// @vitest-environment jsdom
// T18 — the native composer: which calls Send makes, in which order, and what it says.

import { act, createRef, useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, useLocation } from "react-router-dom";
import { toast } from "../../lib/toast";
import { effectiveBody } from "../commands/settings/commandsFake.testkit";
import { EMPTY_OVERLAY } from "../commands/settings/overlayOps";
import { TERM_COMMANDS_KEY } from "../commands/settings/useTermCommands";
import type { OverlayPut } from "../../api/generated/OverlayPut";
import { Composer, DRAFT_DEBOUNCE_MS, DRAFT_TTL_MS, saveDraft, type ComposerHandle, type ComposerProps } from "./Composer";
import type { Drive } from "./driveApi";
import { ASKING, INPUT_BOX, answered, until } from "../attach/attach.testkit";
import { FILE_MAX_BYTES, fetchTransport } from "../files/filesApi";
import { resetRecent } from "../files/recentStore";
import { resetUploads, setUploadTransport } from "../files/uploadRunner";
import { resetStillAskingForTests } from "../needs/stillAsking";
import { fakeTouchScreen, focusLog, pageIs } from "./keyboard.testkit";
import { CAPTION } from "./planSend";
import { LIVE_SESSIONS_KEY } from "../../hooks/useLiveSessions";
import { TAKEN_WAIT_MS, forgetSent, notTaken } from "./sendTaken";
import { MoreActionsContext, createMoreActions, type MoreActionsStore } from "./moreActions";
import { fakeDt } from "../upload.testkit";
import {
  byId,
  click,
  maybeById,
  mkDrive,
  mount,
  rigFetch,
  settle,
  typeInto,
  type FetchRig,
  type Mounted,
} from "./driveTestkit";

let m: Mounted | null = null;
let rig: FetchRig;
// PHUI-TERM: "Edit quick replies" is a row of the More sheet; the replies register it here.
let more: MoreActionsStore;

beforeEach(() => {
  localStorage.clear();
  rig = rigFetch();
  more = createMoreActions();
  setUploadTransport(fetchTransport);
});

afterEach(() => {
  m?.unmount();
  m = null;
  resetUploads();
  resetRecent();
  setUploadTransport(undefined);
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const FILES = "/api/terms/abcd1234/files?name=";
const PASTE = "/api/terms/abcd1234/paste";
/** Hand files to the composer's file input. */
const choose = (...files: File[]): void => {
  const el = byId(m!.host, "kb-drive-file") as HTMLInputElement;
  Object.defineProperty(el, "files", { value: files, configurable: true });
  act(() => void el.dispatchEvent(new Event("change", { bubbles: true })));
};
const pasteInto = (types: string[], files: File[], text?: string): Event => {
  const ev = new Event("paste", { bubbles: true, cancelable: true });
  Object.defineProperty(ev, "clipboardData", { value: fakeDt({ types, files, ...(text === undefined ? {} : { text }) }) });
  act(() => void byId(m!.host, "kb-drive-input").dispatchEvent(ev));
  return ev;
};
const picture = (name = "p.png"): File => new File([new Uint8Array(16)], name, { type: "image/png" });
const tooBig = (): File => Object.defineProperty(picture("big.png"), "size", { value: FILE_MAX_BYTES + 1 });
const texts = (): unknown[] => rig.calls.filter((c) => c.url === PASTE).map((c) => c.json?.text);

interface HostProps {
  drive: Drive;
  bracketPaste?: boolean | null;
  blocked?: boolean;
  bound?: boolean;
  onTyped?: () => void;
  onSent?: () => void;
  hold?: ComposerProps["hold"];
}

/** The composer with the caption state a real dock would hold. */
function Host({ drive, bracketPaste = true, blocked = false, bound = true, onTyped, onSent, hold }: HostProps) {
  const [caption, setCaption] = useState<string | null>(null);
  return (
    <MoreActionsContext.Provider value={more}>
      <Composer
        drive={drive}
        bracketPaste={bracketPaste}
        blocked={blocked}
        bound={bound}
        caption={caption}
        onCaption={setCaption}
        onTyped={onTyped}
        {...(onSent ? { onSent } : {})}
        hold={hold}
      />
    </MoreActionsContext.Provider>
  );
}

/** Press the More sheet's "Edit quick replies" row (the registered action). */
const pressEditReplies = (): void => {
  const run = more.get().replies;
  if (!run) throw new Error("no replies action registered");
  act(() => run());
};

function Where() {
  const l = useLocation();
  return <i data-testid="where">{`${l.pathname}${l.hash}`}</i>;
}

const input = (): HTMLTextAreaElement => byId(m!.host, "kb-drive-input") as HTMLTextAreaElement;
const caption = (): string | null => maybeById(m!.host, "kb-drive-caption")?.textContent ?? null;
const send = async (): Promise<void> => {
  click(byId(m!.host, "kb-drive-send"));
  await settle();
};

describe("Send when done", () => {
  it("keeps the message instead of sending it, and leaves an empty field", async () => {
    const hold = vi.fn(async () => null);
    const onSent = vi.fn();
    m = mount(<Host drive={mkDrive({ harness: "omp" })} hold={hold} onSent={onSent} />);
    typeInto(input(), "then run the tests");
    click(byId(m.host, "kb-drive-when-done"));
    await settle();
    expect(hold).toHaveBeenCalledExactlyOnceWith("then run the tests");
    expect(input().value).toBe("");
    expect(onSent).toHaveBeenCalledExactlyOnceWith(false);
    expect(rig.calls).toHaveLength(0);
  });

  it("a message that cannot wait stays in the field, with the reason", async () => {
    m = mount(<Host drive={mkDrive({ harness: "omp" })} hold={async () => "It cannot wait."} />);
    typeInto(input(), "/model");
    click(byId(m.host, "kb-drive-when-done"));
    await settle();
    expect(input().value).toBe("/model");
    expect(caption()).toBe("It cannot wait.");
    expect(rig.calls).toHaveLength(0);
  });

  it("is not there when there is nothing to wait for", () => {
    m = mount(<Host drive={mkDrive({ harness: "omp" })} />);
    expect(maybeById(m.host, "kb-drive-when-done")).toBeNull();
  });
});

describe("without its terminal on the page (openWith)", () => {
  function Alone(p: Partial<ComposerProps>) {
    const [caption, setCaption] = useState<string | null>(null);
    return (
      <MoreActionsContext.Provider value={more}>
        <Composer drive={mkDrive({ harness: "omp" })} bracketPaste blocked={false} bound caption={caption} onCaption={setCaption} {...p} />
      </MoreActionsContext.Provider>
    );
  }

  it("a command that opens no menu is run: its text, then the named Enter", async () => {
    const openWith = vi.fn();
    m = mount(<Alone openWith={openWith} />);
    typeInto(input(), "/compact keep the plan");
    await send();
    expect(rig.calls.map((c) => [c.url.split("/").pop(), c.json?.text ?? c.json?.keys, c.json?.enter])).toEqual([
      ["paste", "/compact keep the plan", undefined],
      ["keys", ["Enter"], undefined],
    ]);
    expect(input().value).toBe("");
    expect(openWith).not.toHaveBeenCalled();
  });

  it("what may open a menu, and a message to an unbound terminal, go to the host; the draft goes with them", async () => {
    const openWith = vi.fn();
    for (const [text, bound] of [
      ["/model", true],
      ["@src/main.rs explain", true],
      ["hello", false],
    ] as const) {
      m = mount(<Alone openWith={openWith} bound={bound} />);
      typeInto(input(), text);
      await send();
      expect(openWith).toHaveBeenLastCalledWith(text);
      m.unmount();
      m = mount(<Alone openWith={openWith} />);
      expect(input().value).toBe("");
      m.unmount();
      m = null;
    }
    expect(rig.calls).toHaveLength(0);
  });

  it("nothing is typed into a question; the message waits", async () => {
    m = mount(<Alone openWith={vi.fn()} blocked />);
    typeInto(input(), "go ahead");
    await send();
    expect(rig.calls).toHaveLength(0);
    expect(caption()).toBe(CAPTION.answerFirst);
    expect(input().value).toBe("go ahead");
  });

  it("Enter sends only where asked to, never with Shift nor while an input method chooses a word", async () => {
    const enter = async (init: KeyboardEventInit = {}): Promise<void> => {
      act(() => void input().dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true, ...init })));
      await settle();
    };
    m = mount(<Alone openWith={vi.fn()} />);
    typeInto(input(), "one");
    await enter();
    expect(rig.calls).toHaveLength(0);
    m.unmount();

    m = mount(<Alone openWith={vi.fn()} enterSends />);
    typeInto(input(), "one");
    await enter({ shiftKey: true });
    await enter({ isComposing: true });
    expect(rig.calls).toHaveLength(0);
    await enter();
    expect(rig.calls.map((c) => c.json?.text)).toEqual(["one"]);
  });

  it("another part of the page adds to the message, or sends beside it", async () => {
    const handle = createRef<ComposerHandle>();
    m = mount(<Alone openWith={vi.fn()} handleRef={handle} />);
    act(() => handle.current!.insert("look at"));
    act(() => handle.current!.insert("/a/path"));
    expect(input().value).toBe("look at /a/path");
    act(() => handle.current!.send("run the tests"));
    await settle();
    expect(rig.calls.map((c) => c.json?.text)).toEqual(["run the tests"]);
    expect(input().value).toBe("look at /a/path");
  });
});

describe("a question that was answered since its row was read (Claude)", () => {
  let screen: Promise<{ text: string; prompt: unknown }>;
  const start = (over: Partial<ComposerProps> = {}): void => {
    const inner = globalThis.fetch;
    let row = { session_id: "s1", term: "abcd1234", harness: "claude", state: "working", blocked: true, blocked_since_unix: 5 };
    const says = (body: unknown): Response => ({ ok: true, status: 200, json: async () => body }) as unknown as Response;
    vi.stubGlobal("fetch", async (url: string, init?: RequestInit) => {
      if (url.endsWith("/live-status")) return says({ sessions: [row] });
      if (!url.endsWith("/read")) return inner(url, init);
      const body = await screen;
      // As the daemon: a read that finds the input box closes the question.
      if (body.prompt === null) row = { ...row, blocked: false };
      return says(body);
    });
    const qc = new QueryClient();
    qc.setQueryData(LIVE_SESSIONS_KEY, [row]);
    function Asked() {
      const [caption, setCaption] = useState<string | null>(null);
      return (
        <QueryClientProvider client={qc}>
          <MoreActionsContext.Provider value={more}>
            <Composer drive={mkDrive({ harness: "claude" })} bracketPaste blocked bound caption={caption} onCaption={setCaption} {...over} />
          </MoreActionsContext.Provider>
        </QueryClientProvider>
      );
    }
    m = mount(<Asked />);
  };
  beforeEach(() => {
    screen = Promise.resolve(INPUT_BOX);
  });
  afterEach(() => {
    resetStillAskingForTests();
    forgetSent("abcd1234");
  });

  it("with the terminal on the page the message goes with its Enter", async () => {
    start();
    typeInto(input(), "go on");
    await send();
    await settle(20);
    expect(rig.calls.filter((c) => c.url === PASTE).map((c) => [c.json?.text, c.json?.enter])).toEqual([["go on", true]]);
    expect(input().value).toBe("");
  });

  it("what is written while the screen is read stays, and a second press sends nothing", async () => {
    let show: (body: typeof INPUT_BOX) => void = () => undefined;
    screen = new Promise((resolve) => (show = resolve));
    start({ openWith: vi.fn() });
    typeInto(input(), "go on");
    await send();
    expect(texts()).toEqual([]);
    typeInto(input(), "go on\nand the lint");
    act(() => void input().form!.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })));
    show(INPUT_BOX);
    await settle(20);
    expect(texts()).toEqual(["go on"]);
    expect(input().value).toBe("and the lint");
  });

  it("a question that still stands keeps the message in the field", async () => {
    screen = Promise.resolve(ASKING);
    start({ openWith: vi.fn() });
    typeInto(input(), "go on");
    await send();
    await settle(20);
    expect(texts()).toEqual([]);
    expect(input().value).toBe("go on");
    expect(caption()).toBe(CAPTION.answerFirst);
  });
});

describe("a message the agent does not take", () => {
  const row = (state: string, since_unix: number) => ({ session_id: "s1", term: "abcd1234", state, blocked: false, since_unix });
  const client = (): QueryClient => {
    const qc = new QueryClient();
    qc.setQueryData(LIVE_SESSIONS_KEY, [row("waiting", 100)]);
    return qc;
  };
  let leave: () => void = () => {};
  /** A host that keeps the caption, as a dock does, and can take the composer off the page. */
  function Dock() {
    const [caption, setCaption] = useState<string | null>(null);
    const [there, setThere] = useState(true);
    leave = () => setThere(false);
    return (
      <MoreActionsContext.Provider value={more}>
        <i data-testid="said">{caption}</i>
        {there ? <Composer drive={mkDrive({ harness: "omp" })} bracketPaste blocked={false} bound caption={caption} onCaption={setCaption} /> : null}
      </MoreActionsContext.Provider>
    );
  }
  const start = async (): Promise<QueryClient> => {
    const qc = client();
    m = mount(
      <QueryClientProvider client={qc}>
        <Dock />
      </QueryClientProvider>,
    );
    typeInto(input(), "here is the token");
    await send();
    return qc;
  };
  const later = async (ms: number): Promise<void> => {
    await act(async () => void (await vi.advanceTimersByTimeAsync(ms)));
  };
  const said = (): string => byId(m!.host, "said").textContent ?? "";

  // Only the watch's clock: the replies of the fake fetch come as ever.
  beforeEach(() => vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] }));
  afterEach(() => {
    forgetSent("abcd1234");
    vi.useRealTimers();
  });

  it("is said under the field, and no more once the turn starts", async () => {
    const qc = await start();
    expect(texts()).toEqual(["here is the token"]);
    await later(TAKEN_WAIT_MS);
    expect(said()).toBe(notTaken("omp"));
    act(() => void qc.setQueryData(LIVE_SESSIONS_KEY, [row("working", 107)]));
    await later(0);
    expect(said()).toBe("");
    expect(texts()).toHaveLength(1);
  });

  it("is a toast when the composer has left the page", async () => {
    const info = vi.spyOn(toast, "info");
    await start();
    act(() => leave());
    await later(TAKEN_WAIT_MS);
    expect(info).toHaveBeenCalledExactlyOnceWith(notTaken("omp"));
  });
});

describe("Composer", () => {
  it("is a real textarea with the phone IME attributes, not inputmode none", () => {
    m = mount(<Host drive={mkDrive()} />);
    const ta = input();
    expect(ta.tagName).toBe("TEXTAREA");
    expect(ta.getAttribute("enterkeyhint")).toBe("send");
    expect(ta.getAttribute("autocapitalize")).toBe("sentences");
    expect(ta.getAttribute("autocorrect")).toBe("on");
    expect(ta.getAttribute("spellcheck")).toBe("true");
    expect(ta.inputMode).not.toBe("none");
  });

  it("(a) multi-line without bracketed paste: zero requests, the refusal caption, the text stays", async () => {
    m = mount(<Host drive={mkDrive()} bracketPaste={false} />);
    typeInto(input(), "line one\nline two");
    await send();
    expect(rig.calls).toHaveLength(0);
    expect(caption()).toBe(CAPTION.refuse);
    expect(input().value).toBe("line one\nline two");
  });

  it("(b) /compact is pasted and never entered", async () => {
    m = mount(<Host drive={mkDrive()} />);
    typeInto(input(), "/compact");
    await send();
    expect(rig.urls()).toEqual(["/api/terms/abcd1234/paste"]);
    expect(rig.calls[0].json?.text).toBe("/compact");
    expect(caption()).toBe(CAPTION.pastedOnly);
    expect(input().value).toBe("");
  });

  it("@file is pasted and never entered either", async () => {
    m = mount(<Host drive={mkDrive()} />);
    typeInto(input(), "@src/main.rs");
    await send();
    expect(rig.urls()).toEqual(["/api/terms/abcd1234/paste"]);
  });

  it("(c) a plain message is pasted with Enter in ONE request", async () => {
    const onTyped = vi.fn();
    m = mount(<Host drive={mkDrive()} onTyped={onTyped} />);
    typeInto(input(), "fix the failing test");
    await send();
    expect(rig.urls()).toEqual(["/api/terms/abcd1234/paste"]);
    expect(input().value).toBe("");
    expect(caption()).toBeNull();
    expect(onTyped).toHaveBeenCalledTimes(1);
  });

  it("a blocked session pastes and holds: no Enter, and says to use the choice bar", async () => {
    m = mount(<Host drive={mkDrive()} blocked />);
    typeInto(input(), "go ahead");
    await send();
    expect(rig.urls()).toEqual(["/api/terms/abcd1234/paste"]);
    expect(caption()).toBe(CAPTION.holding);
    // An answer, not the standing sentence.
    expect(document.querySelector('[data-testid="kb-drive-caption"][data-standing]')).toBeNull();
  });

  it("an unbound terminal pastes but keeps Enter off, and says so", async () => {
    m = mount(<Host drive={mkDrive()} bound={false} />);
    expect(caption()).toBe(CAPTION.unbound);
    expect(document.querySelector('[data-testid="kb-drive-caption"][data-standing]')).not.toBeNull();
    typeInto(input(), "hello");
    await send();
    expect(rig.urls()).toEqual(["/api/terms/abcd1234/paste"]);
    expect(caption()).toBe(CAPTION.unbound);
  });

  it("(d) an Enter refusal keeps 'pasted, not sent', clears the text and raises no error toast", async () => {
    const err = vi.spyOn(toast, "err");
    rig.reply(200, {
      entered: false,
      enter_error: { status: 409, type: "urn:kb:errors:term-blocked", detail: "the bound session is blocked" },
    });
    m = mount(<Host drive={mkDrive()} />);
    typeInto(input(), "hello");
    await send();
    expect(rig.urls()).toEqual(["/api/terms/abcd1234/paste"]);
    expect(caption()).toBe("Pasted, not sent: the bound session is blocked");
    expect(input().value).toBe("");
    expect(err).not.toHaveBeenCalled();
  });

  it("(d) a refused multi-line paste keeps the textarea and shows the refusal", async () => {
    rig.reply(422, { type: "urn:kb:errors:terminal-refused", detail: "multi-line paste refused" });
    m = mount(<Host drive={mkDrive()} bracketPaste={null} />);
    typeInto(input(), "a\nb");
    await send();
    expect(rig.urls()).toEqual(["/api/terms/abcd1234/paste"]);
    expect(input().value).toBe("a\nb");
    expect(caption()).toBe(CAPTION.refuse);
  });

  it("any other paste failure is a toast (never swallowed) and keeps the text", async () => {
    const err = vi.spyOn(toast, "err");
    rig.reply(503, { type: "urn:kb:errors:terminal-runner-unavailable", detail: "terminal runner unavailable" });
    m = mount(<Host drive={mkDrive()} />);
    typeInto(input(), "hello");
    await send();
    expect(err).toHaveBeenCalledWith("terminal runner unavailable");
    expect(input().value).toBe("hello");
    expect(rig.urls()).toEqual(["/api/terms/abcd1234/paste"]);
  });

  it("(e) claude `/bg` asks before ANY request; declining sends nothing and keeps the text", async () => {
    const confirm = vi.fn(async () => {
      expect(rig.calls, "the guard must run before the first request").toHaveLength(0);
      return false;
    });
    m = mount(<Host drive={mkDrive({ harness: "claude", confirm })} />);
    typeInto(input(), "/bg");
    await send();
    expect(confirm).toHaveBeenCalledTimes(1);
    expect(rig.calls).toHaveLength(0);
    expect(input().value).toBe("/bg");
  });

  it("(e) claude `/bg` is pasted (never entered) once confirmed", async () => {
    const confirm = vi.fn(async () => true);
    m = mount(<Host drive={mkDrive({ harness: "claude", confirm })} />);
    typeInto(input(), "/bg");
    await send();
    expect(confirm).toHaveBeenCalledTimes(1);
    expect(rig.urls()).toEqual(["/api/terms/abcd1234/paste"]);
  });

  it("(f) every request carries the viewer", async () => {
    m = mount(<Host drive={mkDrive({ viewer: "ws-zzzz000001" })} />);
    typeInto(input(), "hello");
    await send();
    expect(rig.calls).toHaveLength(1);
    for (const c of rig.calls) expect(c.json?.viewer).toBe("ws-zzzz000001");
  });

  it("Send and attach never take focus on press (the textarea keeps the soft keyboard)", () => {
    m = mount(<Host drive={mkDrive()} />);
    for (const id of ["kb-drive-send", "kb-drive-attach"]) {
      const ev = new MouseEvent("mousedown", { bubbles: true, cancelable: true });
      byId(m.host, id).dispatchEvent(ev);
      expect(ev.defaultPrevented, id).toBe(true);
    }
  });

  it("brings the soft keyboard back to a message field that kept the focus, and lets go when the page is hidden; the draft stays", () => {
    let clock = 10_000;
    vi.spyOn(performance, "now").mockImplementation(() => clock);
    const screen = fakeTouchScreen();
    try {
      const handle = createRef<ComposerHandle>();
      m = mount(<Composer drive={mkDrive()} bracketPaste blocked={false} bound caption={null} onCaption={() => {}} handleRef={handle} />);
      const field = byId(m.host, "kb-drive-input") as HTMLTextAreaElement;
      typeInto(field, "half a sentence");
      act(() => handle.current!.focus());
      clock += 60_000;
      const log = focusLog(field);
      act(() => handle.current!.focus());
      expect(log).toEqual(["blur", "focus"]);
      screen.keyboard(true);
      clock += 60_000;
      act(() => handle.current!.focus());
      expect(log).toEqual(["blur", "focus"]);
      act(() => pageIs("hidden"));
      act(() => pageIs("visible"));
      expect(document.activeElement).not.toBe(field);
      expect(field.value).toBe("half a sentence");
    } finally {
      screen.undo();
    }
  });

  describe("attach files", () => {
    it("opens the reader's files of any kind, several at once, and never the camera by itself", () => {
      m = mount(<Host drive={mkDrive()} />);
      const el = byId(m.host, "kb-drive-file");
      expect(el.getAttribute("capture")).toBeNull();
      expect(el.hasAttribute("accept")).toBe(false);
      expect(el.hasAttribute("multiple")).toBe(true);
      expect(byId(m.host, "kb-drive-attach").getAttribute("aria-label")).toBe("Attach files");
    });

    it("uploads once, writes the returned PATH with a space and no Enter, and shows the file's name", async () => {
      rig.reply(200, answered("p.png", "image"));
      m = mount(<Host drive={mkDrive()} />);
      choose(picture());
      await until(() => expect(byId(m!.host, "kb-drive-chip").textContent).toBe("p.png"));
      expect(rig.urls()).toEqual([`${FILES}p.png`, PASTE]);
      expect(rig.calls[1].json).toMatchObject({ text: "/up/p.png " });
      expect(caption()).toBe("p.png is on the prompt. Type your message, then send.");
      expect(maybeById(m.host, "kb-drive-chip-x")).toBeNull();
    });

    it("refuses a file over 32 MiB client-side: no request, a toast that names it", async () => {
      const err = vi.spyOn(toast, "err");
      m = mount(<Host drive={mkDrive()} />);
      choose(tooBig());
      await until(() => expect(err).toHaveBeenCalledWith("big.png: Over the 32 MiB per-file limit."));
      expect(rig.calls).toHaveLength(0);
    });

    describe("pasting a picture into the textarea", () => {
      it("uploads a pasted picture once and writes its PATH without Enter", async () => {
        rig.reply(200, answered("p.png", "image"));
        m = mount(<Host drive={mkDrive()} />);
        expect(pasteInto(["Files"], [picture()]).defaultPrevented).toBe(true);
        await until(() => expect(texts()).toEqual(["/up/p.png "]));
        expect(rig.urls()).toEqual([`${FILES}p.png`, PASTE]);
      });

      it("leaves a text paste alone (negative control)", async () => {
        m = mount(<Host drive={mkDrive()} />);
        expect(pasteInto(["text/plain"], [], "x").defaultPrevented).toBe(false);
        await settle();
        expect(rig.calls).toHaveLength(0);
      });
    });

    it("explains a server refusal with a toast and writes nothing", async () => {
      const err = vi.spyOn(toast, "err");
      rig.reply(415, { type: "urn:kb:errors:unsupported-media", detail: "not a picture" });
      m = mount(<Host drive={mkDrive()} />);
      choose(picture());
      await until(() => expect(err).toHaveBeenCalledWith("p.png: not a picture"));
      await settle();
      expect(rig.urls()).toEqual([`${FILES}p.png`]);
      expect(maybeById(m.host, "kb-drive-chip")).toBeNull();
    });
  });
});

describe("FUKEYBAR PHONE-8: the draft survives an unmount", () => {
  const ta = (): HTMLTextAreaElement => byId(m!.host, "kb-drive-input") as HTMLTextAreaElement;

  beforeEach(() => {
    localStorage.clear();
  });

  it("type, unmount, remount with the same term id: the text is back; another term gets nothing", () => {
    m = mount(<Host drive={mkDrive()} />);
    typeInto(ta(), "half a thought");
    m.unmount();
    m = mount(<Host drive={mkDrive()} />);
    expect(ta().value).toBe("half a thought");
    m.unmount();
    m = mount(<Host drive={mkDrive({ termId: "other999" })} />);
    expect(ta().value).toBe("");
  });

  it("a successful send clears the stored draft; a failed one keeps it", async () => {
    m = mount(<Host drive={mkDrive()} />);
    typeInto(ta(), "keep me");
    rig.reply(503, { type: "urn:kb:errors:terminal-runner-unavailable", detail: "down" });
    vi.spyOn(toast, "err").mockImplementation(() => 0);
    click(byId(m.host, "kb-drive-send"));
    await settle();
    m.unmount();
    m = mount(<Host drive={mkDrive()} />);
    expect(ta().value).toBe("keep me");
    click(byId(m.host, "kb-drive-send"));
    await settle();
    expect(ta().value).toBe("");
    m.unmount();
    m = mount(<Host drive={mkDrive()} />);
    expect(ta().value).toBe("");
  });

  it("a draft older than the TTL is not restored", () => {
    m = mount(<Host drive={mkDrive()} />);
    typeInto(ta(), "stale");
    m.unmount();
    const now = Date.now();
    vi.spyOn(Date, "now").mockReturnValue(now + 25 * 3600 * 1000);
    m = mount(<Host drive={mkDrive()} />);
    expect(ta().value).toBe("");
  });
});

describe("FUKEYBAR r1 M1: the draft write is debounced", () => {
  const ta = (): HTMLTextAreaElement => byId(m!.host, "kb-drive-input") as HTMLTextAreaElement;

  beforeEach(() => {
    localStorage.clear();
    vi.useFakeTimers();
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  it("several keystrokes write storage once, after the debounce", () => {
    m = mount(<Host drive={mkDrive()} />);
    const set = vi.spyOn(Storage.prototype, "setItem");
    for (const t of ["h", "he", "hel", "hell", "hello"]) typeInto(ta(), t);
    expect(set).not.toHaveBeenCalled();
    vi.advanceTimersByTime(DRAFT_DEBOUNCE_MS + 10);
    expect(set).toHaveBeenCalledTimes(1);
    expect(localStorage.getItem("kb.term.draft.abcd1234")).toContain("hello");
  });

  it("unmounting right after typing still persists the draft", () => {
    m = mount(<Host drive={mkDrive()} />);
    typeInto(ta(), "quick close");
    m.unmount();
    expect(localStorage.getItem("kb.term.draft.abcd1234")).toContain("quick close");
  });

  it("an emptied draft removes the key at once, not after the debounce", () => {
    m = mount(<Host drive={mkDrive()} />);
    typeInto(ta(), "x");
    vi.advanceTimersByTime(DRAFT_DEBOUNCE_MS + 10);
    expect(localStorage.getItem("kb.term.draft.abcd1234")).not.toBeNull();
    typeInto(ta(), "");
    expect(localStorage.getItem("kb.term.draft.abcd1234")).toBeNull();
  });
});

describe("words that go along", () => {
  const along = (i: number): HTMLElement => byId(m!.host, `kb-drive-along-${i}`);
  const texts = (): unknown[] => rig.calls.map((c) => c.json?.text);
  beforeEach(() => localStorage.setItem("kb.term.quickReplies", JSON.stringify(["go on", "+in parallel", "+orchestrate"])));

  it("a ticked word goes behind every message and quick reply until it is unticked, also after a reload", async () => {
    m = mount(<Host drive={mkDrive({ harness: "omp" })} />);
    click(along(0));
    expect(rig.calls).toHaveLength(0);
    expect(input().placeholder).toContain("in parallel");
    typeInto(input(), "fix both");
    await send();
    m.unmount();
    m = mount(<Host drive={mkDrive({ harness: "omp" })} />);
    click(byId(m.host, "kb-drive-reply-0"));
    await settle();
    click(along(0));
    typeInto(input(), "and now?");
    await send();
    expect(texts()).toEqual(["fix both in parallel", "go on in parallel", "and now?"]);
  });

  it("goes with a message that is sent when the agent is done, not with an answer", async () => {
    const hold = vi.fn(async () => null);
    m = mount(<Host drive={mkDrive({ harness: "omp" })} hold={hold} />);
    click(along(1));
    typeInto(input(), "then the tests");
    click(byId(m.host, "kb-drive-when-done"));
    await settle();
    expect(hold).toHaveBeenCalledExactlyOnceWith("then the tests orchestrate");
    m.unmount();
    m = mount(<Host drive={mkDrive({ harness: "omp" })} blocked />);
    typeInto(input(), "2");
    await send();
    expect(texts()).toEqual(["2"]);
  });
});

describe("FUKEYBAR FEATURES-3: quick replies go through planSend", () => {
  beforeEach(() => {
    localStorage.clear();
  });

  const chips = (): HTMLElement[] =>
    [...m!.host.querySelectorAll<HTMLElement>('[data-testid^="kb-drive-reply-"]')].filter((e) =>
      /^kb-drive-reply-\d+$/.test(e.dataset.testid ?? ""),
    );

  it("a plain reply is one paste request carrying enter, and leaves the draft alone", async () => {
    m = mount(<Host drive={mkDrive()} />);
    typeInto(byId(m.host, "kb-drive-input") as HTMLTextAreaElement, "my draft");
    const first = chips()[0];
    const label = first.textContent ?? "";
    expect(label.length).toBeGreaterThan(0);
    click(first);
    await settle();
    expect(rig.urls()).toEqual(["/api/terms/abcd1234/paste"]);
    expect(rig.calls[0].json?.text).toBe(label);
    expect(rig.calls[0].json?.enter).toBe(true);
    expect((byId(m.host, "kb-drive-input") as HTMLTextAreaElement).value).toBe("my draft");
  });

  it("while blocked a reply only pastes and says the session is waiting", async () => {
    m = mount(<Host drive={mkDrive()} blocked />);
    click(chips()[0]);
    await settle();
    expect(rig.urls()).toEqual(["/api/terms/abcd1234/paste"]);
    expect(byId(m.host, "kb-drive-caption").textContent).toBe(CAPTION.holding);
  });

  it("a reply starting with / is pasted only", async () => {
    localStorage.setItem("kb.term.quickReplies", JSON.stringify(["/compact"]));
    m = mount(<Host drive={mkDrive()} />);
    click(chips()[0]);
    await settle();
    expect(rig.urls()).toEqual(["/api/terms/abcd1234/paste"]);
    expect(byId(m.host, "kb-drive-caption").textContent).toBe(CAPTION.pastedOnly);
  });

  it("editing persists: one reply per line, blanks dropped, capped", () => {
    m = mount(<Host drive={mkDrive()} />);
    expect(maybeById(m.host, "kb-drive-replies-edit")).toBeNull();
    pressEditReplies();
    typeInto(byId(m.host, "kb-drive-replies-text") as HTMLTextAreaElement, "ship it\n\n  go on  \n");
    click(byId(m.host, "kb-drive-replies-save"));
    expect(chips().map((c) => c.textContent)).toEqual(["ship it", "go on"]);
    expect(JSON.parse(localStorage.getItem("kb.term.quickReplies") ?? "null")).toEqual(["ship it", "go on"]);
    m.unmount();
    m = mount(<Host drive={mkDrive()} />);
    expect(chips().map((c) => c.textContent)).toEqual(["ship it", "go on"]);
  });
});

describe("FUMINPHONE: quick-reply chip guards", () => {
  beforeEach(() => {
    localStorage.clear();
  });
  const chips = (): HTMLElement[] =>
    [...m!.host.querySelectorAll<HTMLElement>('[data-testid^="kb-drive-reply-"]')].filter((e) =>
      /^kb-drive-reply-\d+$/.test(e.dataset.testid ?? ""),
    );

  it("a multi-line reply never becomes a chip (so it cannot be sent line by line without bracketed paste)", async () => {
    localStorage.setItem("kb.term.quickReplies", JSON.stringify(["first\nsecond", "single"]));
    m = mount(<Host drive={mkDrive()} bracketPaste={false} />);
    expect(chips().map((c) => c.textContent)).toEqual(["single"]);
  });

  it("a reply starting with @ is pasted only and never entered", async () => {
    localStorage.setItem("kb.term.quickReplies", JSON.stringify(["@notes.md"]));
    m = mount(<Host drive={mkDrive()} />);
    click(chips()[0]);
    await settle();
    expect(rig.urls()).toEqual(["/api/terms/abcd1234/paste"]);
    expect(rig.calls[0].json?.enter).toBeUndefined();
    expect(byId(m.host, "kb-drive-caption").textContent).toBe(CAPTION.pastedOnly);
  });

  it("a reply whose Enter was refused says pasted-not-sent and leaves the draft alone", async () => {
    rig.reply(200, {
      entered: false,
      enter_error: { status: 409, type: "urn:kb:errors:term-blocked", detail: "the bound session is blocked" },
    });
    m = mount(<Host drive={mkDrive()} />);
    typeInto(input(), "my draft");
    click(chips()[0]);
    await settle();
    expect(caption()).toBe("Pasted, not sent: the bound session is blocked");
    expect(input().value).toBe("my draft");
  });

  it("the chips are disabled while a send is in flight (a busy terminal gets one request)", async () => {
    let release: (r: Response) => void = () => {};
    const calls: string[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn((url: string) => {
        calls.push(url);
        return new Promise<Response>((res) => {
          release = res;
        });
      }),
    );
    m = mount(<Host drive={mkDrive()} />);
    click(chips()[0]);
    await settle();
    expect(calls).toHaveLength(1);
    expect(chips().every((c) => (c as HTMLButtonElement).disabled)).toBe(true);
    click(chips()[1]);
    await settle();
    expect(calls).toHaveLength(1);
    release(new Response("{}", { status: 200, headers: { "Content-Type": "application/json" } }));
    await settle();
    expect(chips().every((c) => !(c as HTMLButtonElement).disabled)).toBe(true);
  });
});

describe("FUMINPHONE: expired drafts are swept on mount", () => {
  const PREFIX = "kb.term.draft.";
  beforeEach(() => {
    localStorage.clear();
  });

  it("removes expired and malformed draft entries of OTHER terminals, keeps fresh ones and other keys", () => {
    const now = Date.now();
    localStorage.setItem(`${PREFIX}stale001`, JSON.stringify({ t: "old", at: now - DRAFT_TTL_MS - 1000 }));
    localStorage.setItem(`${PREFIX}broken01`, "{not json");
    localStorage.setItem(`${PREFIX}wrongsh1`, JSON.stringify({ t: 5, at: "x" }));
    localStorage.setItem(`${PREFIX}fresh001`, JSON.stringify({ t: "keep me", at: now - 1000 }));
    // Not a draft key: never touched, even when it looks expired.
    localStorage.setItem("kb.term.other.stale", JSON.stringify({ t: "x", at: 1 }));
    localStorage.setItem("kb.something", "{not json");
    m = mount(<Host drive={mkDrive()} />);
    expect(localStorage.getItem(`${PREFIX}stale001`)).toBeNull();
    expect(localStorage.getItem(`${PREFIX}broken01`)).toBeNull();
    expect(localStorage.getItem(`${PREFIX}wrongsh1`)).toBeNull();
    expect(localStorage.getItem(`${PREFIX}fresh001`)).not.toBeNull();
    expect(localStorage.getItem("kb.term.other.stale")).not.toBeNull();
    expect(localStorage.getItem("kb.something")).toBe("{not json");
  });

  it("a draft just inside the TTL survives the sweep", () => {
    localStorage.setItem(`${PREFIX}edge0001`, JSON.stringify({ t: "edge", at: Date.now() - DRAFT_TTL_MS + 60_000 }));
    m = mount(<Host drive={mkDrive()} />);
    expect(localStorage.getItem(`${PREFIX}edge0001`)).not.toBeNull();
  });
});

describe("FUMINPHONE: picture paste hardening", () => {
  beforeEach(() => {
    localStorage.clear();
  });

  it("an oversize pasted picture is refused client-side: nothing is requested, a toast says why", async () => {
    const err = vi.spyOn(toast, "err");
    m = mount(<Host drive={mkDrive()} />);
    expect(pasteInto(["Files"], [tooBig()]).defaultPrevented).toBe(true);
    await until(() => expect(err).toHaveBeenCalledWith(expect.stringMatching(/32 MiB/)));
    expect(rig.calls).toHaveLength(0);
  });

  it("a clipboard with text AND a picture is a text paste: left alone, nothing uploaded", async () => {
    m = mount(<Host drive={mkDrive()} />);
    expect(pasteInto(["text/plain", "Files"], [picture()], "12.50").defaultPrevented).toBe(false);
    await settle();
    expect(rig.calls).toHaveLength(0);
  });

  it("a second picture pasted during an upload waits its turn; a message waits for both, the writing does not", async () => {
    const gates: Array<() => void> = [];
    setUploadTransport(async (r) => {
      await new Promise<void>((go) => gates.push(go));
      const name = new URL(r.url, "http://x").searchParams.get("name")!;
      return { status: 200, statusText: "OK", text: JSON.stringify(answered(name, "image")) };
    });
    m = mount(<Host drive={mkDrive()} />);
    pasteInto(["Files"], [picture("a.png")]);
    expect(pasteInto(["Files"], [picture("b.png")]).defaultPrevented).toBe(true);
    await until(() => expect(gates).toHaveLength(1));
    typeInto(input(), "look at these");
    expect(input().value).toBe("look at these");
    expect((byId(m.host, "kb-drive-send") as HTMLButtonElement).disabled).toBe(true);
    // Ctrl+Enter goes round the button.
    act(() => void input().dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", ctrlKey: true, bubbles: true, cancelable: true })));
    await settle();
    expect(rig.calls).toHaveLength(0);
    expect(caption()).toBe(CAPTION.filesOnTheWay);
    gates[0]();
    await until(() => expect(gates).toHaveLength(2));
    gates[1]();
    await until(() => expect(byId(m!.host, "kb-drive-chip").textContent).toBe("2 files"));
    expect(texts()).toEqual(["/up/a.png ", "/up/b.png "]);
    await until(() => expect((byId(m!.host, "kb-drive-send") as HTMLButtonElement).disabled).toBe(false));
    await send();
    await until(() => expect(texts()).toEqual(["/up/a.png ", "/up/b.png ", "look at these"]));
    // They went with that message.
    await until(() => expect(maybeById(m!.host, "kb-drive-chip")).toBeNull());
  });

  it("a paste of three pictures takes all three, and writes them together", async () => {
    for (const n of ["a.png", "b.png", "c.png"]) rig.reply(200, answered(n, "image"));
    m = mount(<Host drive={mkDrive()} />);
    pasteInto(["Files"], [picture("a.png"), picture("b.png"), picture("c.png")]);
    await until(() => expect(texts()).toEqual(["/up/a.png /up/b.png /up/c.png "]));
    await until(() => expect(caption()).toBe("3 files are on the prompt. Type your message, then send."));
  });

  it("the clipboard's one name for every picture is told apart by the time", async () => {
    rig.reply(200, answered("x.png", "image"));
    m = mount(<Host drive={mkDrive()} />);
    pasteInto(["Files"], [picture("image.png")]);
    await until(() => expect(rig.urls()[0]).toMatch(/files\?name=screenshot-\d{6}\.png$/));
  });
});

describe("CMDKEYS: quick replies come from the catalogue", () => {
  beforeEach(() => {
    localStorage.clear();
  });
  const chips = (): HTMLElement[] =>
    [...m!.host.querySelectorAll<HTMLElement>('[data-testid^="kb-drive-reply-"]')].filter((e) =>
      /^kb-drive-reply-\d+$/.test(e.dataset.testid ?? ""),
    );
  const overlay: OverlayPut = {
    harnesses: {
      omp: {
        groups: [
          {
            id: "replies",
            label: "Quick replies",
            items: [
              { id: "qr-1", kind: "reply", label: "ship it", text: "ship it" },
              { id: "qr-args", kind: "reply", label: "with args", text: "do {x}", args: [{ name: "x", hint: "x" }] },
              { id: "qr-multi", kind: "reply", label: "multi", text: "a\nb" },
              { id: "qr-slash", kind: "reply", label: "compact", text: "/compact" },
            ],
          },
        ],
      },
      claude: { groups: [{ id: "replies", label: "Quick replies", items: [{ id: "qr-c", kind: "reply", label: "claude only", text: "claude only" }] }] },
    },
    hidden: { omp: ["reply-yes-proceed", "reply-run-tests", "reply-commit-push"] },
  };
  function withCatalogue(ov: OverlayPut, seed = true) {
    const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    if (seed) qc.setQueryData(TERM_COMMANDS_KEY, effectiveBody(3, ov));
    return (
      <QueryClientProvider client={qc}>
        <MemoryRouter>
          <Host drive={mkDrive()} />
          <Where />
        </MemoryRouter>
      </QueryClientProvider>
    );
  }

  it("renders this harness's catalogue replies (no args, single line) and ignores a populated local key", () => {
    localStorage.setItem("kb.term.quickReplies", JSON.stringify(["local one", "local two"]));
    m = mount(withCatalogue(overlay));
    expect(chips().map((c) => c.textContent)).toEqual(["continue", "ship it", "compact"]);
  });

  it("Edit quick replies goes to Settings > Terminal commands, not the local editor, and there is no Edit chip", () => {
    m = mount(withCatalogue(overlay));
    expect(maybeById(m.host, "kb-drive-replies-edit")).toBeNull();
    expect(byId(m.host, "where").textContent).toBe("/");
    pressEditReplies();
    expect(byId(m.host, "where").textContent).toBe("/settings#terminal-commands");
    expect(maybeById(m.host, "kb-drive-replies-editor")).toBeNull();
  });

  it("a tap still goes through planSend: a / reply is pasted only", async () => {
    m = mount(withCatalogue(overlay));
    const slash = chips().find((c) => c.textContent === "compact")!;
    click(slash);
    await settle();
    expect(rig.urls()).toEqual(["/api/terms/abcd1234/paste"]);
    expect(rig.calls[0].json?.text).toBe("/compact");
    expect(rig.calls[0].json?.enter).toBeUndefined();
    expect(byId(m.host, "kb-drive-caption").textContent).toBe(CAPTION.pastedOnly);
  });

  it("while the catalogue has no data the local list serves, with the old editor", () => {
    localStorage.setItem("kb.term.quickReplies", JSON.stringify(["local one"]));
    // No seeded data and a query client whose fetch is the rig's empty `{}` answer: no usable catalogue yet.
    m = mount(withCatalogue(EMPTY_OVERLAY, false));
    expect(chips().map((c) => c.textContent)).toEqual(["local one"]);
    expect(maybeById(m.host, "kb-drive-replies-edit")).toBeNull();
    // The More row opens the local editor in place of the row.
    pressEditReplies();
    expect(maybeById(m.host, "kb-drive-replies-editor")).not.toBeNull();
  });

  it("a failing catalogue fetch falls back to the local list", async () => {
    localStorage.setItem("kb.term.quickReplies", JSON.stringify(["local one"]));
    rig.reply(500, { type: "about:blank", title: "boom" });
    m = mount(withCatalogue(EMPTY_OVERLAY, false));
    await settle(12);
    expect(chips().map((c) => c.textContent)).toEqual(["local one"]);
  });
});

// PHONEMIN2: the Long sheet closes on a SEND only; an attach also counts as typing but is not a send.
describe("Composer PHONEMIN2: onSent is the send signal, onTyped stays the typing clock", () => {

  it("a successful send calls onTyped and onSent once each", async () => {
    const onTyped = vi.fn();
    const onSent = vi.fn();
    m = mount(<Host drive={mkDrive()} onTyped={onTyped} onSent={onSent} />);
    typeInto(input(), "fix the failing test");
    await send();
    expect(onTyped).toHaveBeenCalledTimes(1);
    expect(onSent).toHaveBeenCalledTimes(1);
  });

  it("a successful attach calls onTyped but NOT onSent", async () => {
    rig.reply(200, answered("p.png", "image"));
    const onTyped = vi.fn();
    const onSent = vi.fn();
    m = mount(<Host drive={mkDrive()} onTyped={onTyped} onSent={onSent} />);
    choose(picture());
    await until(() => expect(onTyped).toHaveBeenCalled());
    expect(texts()).toEqual(["/up/p.png "]);
    expect(onTyped).toHaveBeenCalledTimes(1);
    expect(onSent).not.toHaveBeenCalled();
  });

  it("says whether the Enter went, after the draft is gone: the host may take the composer away at once", async () => {
    const drafts: Array<string | null> = [];
    const onSent = vi.fn(() => void drafts.push(localStorage.getItem("kb.term.draft.abcd1234")));
    saveDraft("abcd1234", "go on");
    m = mount(<Host drive={mkDrive()} onSent={onSent} />);
    await send();
    expect(onSent).toHaveBeenLastCalledWith(true);
    rig.reply(200, { entered: false, enter_error: { status: 409, detail: "the screen moves" } });
    typeInto(input(), "go on");
    await send();
    expect(onSent).toHaveBeenLastCalledWith(false);
    expect(drafts).toEqual([null, null]);
  });

  it("a host that says itself why nothing was sent gets the reason instead of a toast, and the text stays", async () => {
    const err = vi.spyOn(toast, "err").mockImplementation(() => 0);
    const onFailed = vi.fn();
    rig.reply(503, { type: "urn:kb:errors:terminal-runner-unavailable", detail: "down" });
    m = mount(
      <MoreActionsContext.Provider value={more}>
        <Composer drive={mkDrive()} bracketPaste blocked={false} bound caption={null} onCaption={() => undefined} onFailed={onFailed} />
      </MoreActionsContext.Provider>,
    );
    typeInto(input(), "keep me");
    await send();
    expect(onFailed.mock.calls).toEqual([["down"]]);
    expect(err).not.toHaveBeenCalled();
    expect(input().value).toBe("keep me");
  });

  it("a refused multi-line send calls neither", async () => {
    const onTyped = vi.fn();
    const onSent = vi.fn();
    m = mount(<Host drive={mkDrive()} bracketPaste={false} onTyped={onTyped} onSent={onSent} />);
    typeInto(input(), "a\nb");
    await send();
    expect(onTyped).not.toHaveBeenCalled();
    expect(onSent).not.toHaveBeenCalled();
  });
});

// PHUI-TERM: the one-line composer, the guard line above it and the attachment chip's X.
describe("PHUI-TERM composer", () => {
  it("is ONE line: attach, the textarea, Send; both buttons are icon-only with a stable name and title", () => {
    m = mount(<Host drive={mkDrive()} />);
    const line = m.host.querySelector(".kb-drive__composer-line")!;
    const order = [...line.children].map((e) => (e as HTMLElement).dataset.testid ?? e.tagName.toLowerCase());
    expect(order.filter((x) => x !== "span")).toEqual(["kb-drive-attach", "kb-drive-file", "kb-drive-input", "kb-drive-send"]);
    for (const id of ["kb-drive-attach", "kb-drive-send"]) {
      const b = byId(m.host, id);
      expect(b.textContent, id).toBe("");
      expect(b.querySelector("svg"), id).not.toBeNull();
      expect(b.getAttribute("aria-label"), id).toBe(b.getAttribute("title"));
    }
    expect(byId(m.host, "kb-drive-send").getAttribute("aria-label")).toBe("Send");
    expect(byId(m.host, "kb-drive-send").getAttribute("type")).toBe("submit");
    expect(input().rows).toBe(1);
  });

  it("the textarea says Enter adds a line (an accessible description, not a tooltip)", () => {
    m = mount(<Host drive={mkDrive()} />);
    const id = input().getAttribute("aria-describedby")!;
    expect(m.host.querySelector(`[id="${id}"]`)!.textContent).toMatch(/Enter adds a new line/);
    expect(input().getAttribute("title")).toBeNull();
  });

  it("the guard line is a visible status, first in the form, never a title", async () => {
    m = mount(<Host drive={mkDrive()} bracketPaste={false} />);
    typeInto(input(), "line one\nline two");
    await send();
    const g = byId(m.host, "kb-drive-caption");
    expect(g.getAttribute("role")).toBe("status");
    expect(g.textContent).toBe(CAPTION.refuse);
    expect(g.getAttribute("title")).toBeNull();
    expect(g.parentElement!.firstElementChild).toBe(g);
  });

  it("with a guard host the guard line renders THERE (the dock's slot above the replies), not in the form", async () => {
    const slot = document.createElement("div");
    document.body.appendChild(slot);
    function WithSlot() {
      const [c, setC] = useState<string | null>(null);
      return (
        <MoreActionsContext.Provider value={more}>
          <Composer drive={mkDrive()} bracketPaste={false} blocked={false} bound caption={c} onCaption={setC} guardHost={slot} />
        </MoreActionsContext.Provider>
      );
    }
    m = mount(<WithSlot />);
    typeInto(input(), "a\nb");
    await send();
    expect(slot.querySelector('[data-testid="kb-drive-caption"]')!.textContent).toBe(CAPTION.refuse);
    expect(m.host.querySelector('[data-testid="kb-drive-caption"]')).toBeNull();
    slot.remove();
  });

  it("the chip of a file has no X: it stands on the prompt, and goes with the next message", async () => {
    rig.reply(200, answered("p.png", "image"));
    m = mount(<Host drive={mkDrive()} />);
    choose(picture());
    await until(() => expect(byId(m!.host, "kb-drive-chip").textContent).toBe("p.png"));
    expect(byId(m.host, "kb-drive-attached").querySelector("button")).toBeNull();
    typeInto(input(), "what is this");
    await until(() => expect((byId(m!.host, "kb-drive-send") as HTMLButtonElement).disabled).toBe(false));
    await send();
    await until(() => expect(maybeById(m!.host, "kb-drive-chip")).toBeNull());
  });

  it("an empty Send stays enabled and sends nothing (the old behaviour, unchanged by the icon button)", async () => {
    // A draft an earlier test left in storage would not be empty.
    localStorage.clear();
    m = mount(<Host drive={mkDrive()} />);
    expect(input().value).toBe("");
    expect((byId(m.host, "kb-drive-send") as HTMLButtonElement).disabled).toBe(false);
    await send();
    expect(rig.calls).toHaveLength(0);
  });
});

describe("files that are no pictures", () => {
  const txt = (): File => new File(["hi"], "n.txt", { type: "text/plain" });

  /** Under a conversation, held by its handle. */
  function Held({ handleRef }: { handleRef: ComposerProps["handleRef"] }) {
    const [caption, setCaption] = useState<string | null>(null);
    return (
      <MoreActionsContext.Provider value={more}>
        <Composer drive={mkDrive()} bracketPaste blocked={false} bound caption={caption} onCaption={setCaption} openWith={vi.fn()} handleRef={handleRef} />
      </MoreActionsContext.Provider>
    );
  }
  const held = (): ComposerHandle => {
    const handle = createRef<ComposerHandle>();
    m = mount(<Held handleRef={handle} />);
    return handle.current!;
  };

  it("a picture and a text file go by one door, one after the other; the picture is written in a paste of its own", async () => {
    rig.reply(200, answered("p.png", "image"));
    rig.reply(200, answered("n.txt"));
    const h = held();
    act(() => h.attachFiles([picture(), txt()]));
    await until(() => expect(texts()).toEqual(["/up/p.png ", "@/up/n.txt "]));
    expect(rig.urls()).toEqual([`${FILES}p.png`, `${FILES}n.txt`, PASTE, PASTE]);
    await until(() => expect(byId(m!.host, "kb-drive-chip").textContent).toBe("2 files"));
  });

  it("says which file was not taken and writes the others", async () => {
    const err = vi.spyOn(toast, "err").mockImplementation(() => 0);
    rig.reply(200, answered("n.txt"));
    const h = held();
    act(() => h.attachFiles([new File([], "empty.log"), txt()]));
    await until(() => expect(texts()).toEqual(["@/up/n.txt "]));
    expect(err.mock.calls.map((c) => c[0])).toEqual(["empty.log: That file is empty."]);
  });

  it("files that could not be written are not blamed on the first one, and are not uploaded again", async () => {
    const err = vi.spyOn(toast, "err").mockImplementation(() => 0);
    rig.reply(200, answered("p.png", "image"));
    rig.reply(200, answered("n.txt"));
    rig.reply(503, { type: "urn:kb:errors:terminal-runner-unavailable", detail: "down" });
    const h = held();
    act(() => h.attachFiles([picture(), txt()]));
    await until(() => expect(err.mock.calls.map((c) => c[0])).toEqual(["Uploaded, but not written on the prompt: down"]));
    expect(maybeById(m!.host, "kb-drive-chip")).toBeNull();
    act(() => err.mock.calls[0][1]!.onClick());
    await until(() => expect(texts()).toEqual(["/up/p.png ", "/up/p.png ", "@/up/n.txt "]));
    expect(rig.urls().filter((u) => u.startsWith(FILES))).toHaveLength(2);
  });

  it("a composer that is gone by then says in a notice what stands on the prompt", async () => {
    const ok = vi.spyOn(toast, "ok");
    rig.reply(200, answered("n.txt"));
    const h = held();
    act(() => h.attachFiles([txt()]));
    m!.unmount();
    m = null;
    await until(() => expect(texts()).toEqual(["@/up/n.txt "]));
    await until(() => expect(ok).toHaveBeenCalledWith("n.txt is on the prompt. Type your message, then send."));
  });

  it("files written by another door join the chip", () => {
    const h = held();
    act(() => h.attached("a.txt", 1));
    expect(byId(m!.host, "kb-drive-chip").textContent).toBe("a.txt");
    act(() => h.attached("2 files", 2));
    expect(byId(m!.host, "kb-drive-chip").textContent).toBe("3 files");
  });

  it("a pasted text file (no text on the clipboard) is taken", async () => {
    rig.reply(200, answered("n.txt"));
    m = mount(<Host drive={mkDrive()} />);
    expect(pasteInto(["Files"], [txt()]).defaultPrevented).toBe(true);
    await until(() => expect(texts()).toEqual(["@/up/n.txt "]));
    expect(rig.urls()).toEqual([`${FILES}n.txt`, PASTE]);
  });
});

describe("a quote (QUOTE)", () => {
  it.each(["claude", "omp"])("goes behind what is written, on a new line, with the keyboard and the caret there (%s)", (harness) => {
    const handle = createRef<ComposerHandle>();
    m = mount(<Composer drive={mkDrive({ harness })} bracketPaste blocked={false} bound caption={null} onCaption={() => undefined} handleRef={handle} />);
    act(() => handle.current!.quote('"one" ', false));
    expect(input().value).toBe('"one" ');
    act(() => handle.current!.quote("> a\n> b\n\n", false));
    act(() => handle.current!.quote('"two" ', false));
    expect(input().value).toBe('"one" \n> a\n> b\n\n"two" ');
    expect(document.activeElement).toBe(input());
    expect(input().selectionStart).toBe(input().value.length);
    expect(rig.calls).toEqual([]);
  });

  it("inline: a space and no line break", () => {
    const handle = createRef<ComposerHandle>();
    m = mount(<Composer drive={mkDrive({ harness: "shell" })} bracketPaste blocked={false} bound caption={null} onCaption={() => undefined} handleRef={handle} />);
    typeInto(input(), "echo");
    act(() => handle.current!.quote('"one" ', true));
    act(() => handle.current!.quote('"two" ', true));
    expect(input().value).toBe('echo "one" "two" ');
  });
});
