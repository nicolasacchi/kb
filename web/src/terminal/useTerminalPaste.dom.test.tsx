// @vitest-environment jsdom
// FUTERMPASTE / ATTACH — files pasted into, dropped on or handed to the desktop panel.

import { act, useRef, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { __resetToasts, peekToasts } from "../lib/toast";
import { answered, idle, kindOf, okAnswer, until } from "./attach/attach.testkit";
import { DropHint } from "./attach/AttachStatus";
import { DRAG_GONE_MS } from "./attach/useFileDrop";
import type { TransportRequest, TransportResponse } from "./files/filesApi";
import { resetRecent } from "./files/recentStore";
import { resetUploads, setUploadTransport } from "./files/uploadRunner";
import { NOTHING_TO_PASTE, useTerminalPaste } from "./useTerminalPaste";
import { fakeDt } from "./upload.testkit";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const png = (name = "p.png", size = 4): File => new File([new Uint8Array(size)], name, { type: "image/png" });
const txt = (name = "n.txt"): File => new File(["hi"], name, { type: "text/plain" });
const nameOf = (r: TransportRequest): string => new URL(r.url, "http://x").searchParams.get("name") ?? "";
const oversize = (name: string): File => ({ name, size: 32 * 1024 * 1024 + 1, type: "" }) as File;

let root: Root | null = null;
let container: HTMLElement | null = null;
let seen: TransportRequest[] = [];
let pasted: string[] = [];
let said: string[] = [];
let childSaw: string[] = [];

function Pane({ id, active = true, harness = "claude" }: { id: string; active?: boolean; harness?: string }) {
  const hostRef = useRef<HTMLDivElement | null>(null);
  const [panel, setPanel] = useState<HTMLDivElement | null>(null);
  const files = useTerminalPaste({
    hostRef,
    dropEl: panel,
    termId: id,
    harness,
    viewer: null,
    active,
    say: (m) => said.push(m),
    focus: () => hostRef.current?.querySelector("textarea")?.focus(),
  });
  return (
    <div ref={setPanel} data-testid={`pane-${id}`}>
      <div data-testid={`bar-${id}`} />
      <div data-testid={`own-${id}`} />
      <div ref={hostRef}>
        <textarea data-testid={`ta-${id}`} />
      </div>
      {files.over ? <DropHint /> : null}
    </div>
  );
}

const at = (id: string): HTMLElement => container!.querySelector<HTMLElement>(`[data-testid="${id}"]`)!;
const hints = (): string[] =>
  [...container!.querySelectorAll('[data-testid="kb-attach-drop"]')].map((h) => (h.parentElement as HTMLElement).dataset.testid ?? "");

function mountRig(props: { active?: boolean; harness?: string } = {}): HTMLElement {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  act(() =>
    root!.render(
      <>
        <Pane id="one" {...props} />
        <Pane id="two" {...props} />
      </>,
    ),
  );
  const ta = at("ta-one");
  ta.addEventListener("paste", () => childSaw.push("paste"));
  return ta;
}

async function fire(el: Element, type: string, dt: DataTransfer): Promise<Event> {
  const ev = new Event(type, { bubbles: true, cancelable: true });
  Object.defineProperty(ev, type === "paste" ? "clipboardData" : "dataTransfer", { value: dt });
  await act(async () => {
    el.dispatchEvent(ev);
  });
  return ev;
}

beforeEach(() => {
  seen = [];
  pasted = [];
  said = [];
  childSaw = [];
  setUploadTransport(async (r) => {
    seen.push(r);
    return okAnswer(answered(nameOf(r), kindOf(nameOf(r))));
  });
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init: RequestInit) => {
      const id = /terms\/([^/]+)\/paste$/.exec(url)?.[1];
      pasted.push(`${id}:${(JSON.parse(init.body as string) as { text: string }).text}`);
      return new Response("{}", { status: 200 });
    }),
  );
});

afterEach(() => {
  if (root) act(() => root!.unmount());
  container?.remove();
  root = null;
  resetUploads();
  resetRecent();
  setUploadTransport(undefined);
  __resetToasts();
  vi.unstubAllGlobals();
});

describe("a paste with files", () => {
  it("a picture: uploaded once by the files door, its path written with a space and no Enter, xterm never sees it", async () => {
    const ta = mountRig();
    const ev = await fire(ta, "paste", fakeDt({ types: ["Files"], files: [png("image.png")] }));
    await until(() => expect(pasted).toHaveLength(1));
    expect(seen).toHaveLength(1);
    expect(seen[0].url).toMatch(/^\/api\/terms\/one\/files\?name=screenshot-\d{6}\.png&keep=0$/);
    expect(seen[0].headers["X-Kb-Intent"]).toBe("terminal");
    expect(pasted[0]).toMatch(/^one:\/up\/screenshot-\d{6}\.png $/);
    expect(ev.defaultPrevented).toBe(true);
    expect(childSaw).toEqual([]);
    await until(() => expect(said.at(-1)).toMatch(/^screenshot-\d{6}\.png is on the prompt\. Type your message, then send\.$/));
  });

  it("a picture over 8 MiB goes too: the one limit is 32 MiB", async () => {
    const ta = mountRig();
    await fire(ta, "paste", fakeDt({ types: ["Files"], files: [png("big.png", 8 * 1024 * 1024 + 1)] }));
    await until(() => expect(pasted).toEqual(["one:/up/big.png "]));
  });

  it("a file of another kind is mentioned", async () => {
    const ta = mountRig();
    await fire(ta, "paste", fakeDt({ types: ["Files"], files: [txt()] }));
    await until(() => expect(pasted).toEqual(["one:@/up/n.txt "]));
    expect(seen[0].url).toBe("/api/terms/one/files?name=n.txt");
  });

  it("in a program that reads no files, the path is written and said as one", async () => {
    const ta = mountRig({ harness: "bash" });
    await fire(ta, "paste", fakeDt({ types: ["Files"], files: [txt()] }));
    await until(() => expect(pasted).toEqual(["one:/up/n.txt "]));
    await until(() => expect(said.at(-1)).toBe("The path of n.txt is on the prompt."));
  });

  it("files copied in a file manager, whose clipboard also has their paths as text, are taken", async () => {
    const ta = mountRig();
    const ev = await fire(ta, "paste", fakeDt({ types: ["text/plain", "Files"], files: [txt()], text: "file:///work/n.txt" }));
    expect(ev.defaultPrevented).toBe(true);
    await until(() => expect(pasted).toEqual(["one:@/up/n.txt "]));
  });
});

describe("any other paste", () => {
  it("text is left to xterm, also with a picture beside it", async () => {
    const ta = mountRig();
    for (const dt of [fakeDt({ types: ["text/plain"], text: "x" }), fakeDt({ types: ["text/plain", "Files"], files: [png()], text: "12.50" })]) {
      expect((await fire(ta, "paste", dt)).defaultPrevented).toBe(false);
    }
    await idle();
    expect(childSaw).toEqual(["paste", "paste"]);
    expect(seen).toEqual([]);
    expect(said).toEqual([]);
  });

  it("neither a file nor text: stopped before xterm, and the reader hears what to press", async () => {
    const ta = mountRig();
    const ev = await fire(ta, "paste", fakeDt({ types: [], text: "" }));
    expect(ev.defaultPrevented).toBe(true);
    expect(childSaw).toEqual([]);
    expect(said).toEqual([NOTHING_TO_PASTE]);
  });

  it("does nothing while inactive (a phone sheet owns its own paste)", async () => {
    const ta = mountRig({ active: false });
    expect((await fire(ta, "paste", fakeDt({ types: ["Files"], files: [png()] }))).defaultPrevented).toBe(false);
    expect((await fire(ta, "drop", fakeDt({ types: ["Files"], files: [png()] }))).defaultPrevented).toBe(false);
    await idle();
    expect(seen).toEqual([]);
  });
});

describe("a drop", () => {
  it.each(["bar-one", "own-one", "ta-one"])("on %s: taken once, anywhere on the panel", async (where) => {
    mountRig();
    const over = fakeDt({ types: ["Files"], files: [txt()] });
    expect((await fire(at(where), "dragover", over)).defaultPrevented).toBe(true);
    expect(over.dropEffect).toBe("copy");
    expect((await fire(at(where), "drop", fakeDt({ types: ["Files"], files: [txt()] }))).defaultPrevented).toBe(true);
    await until(() => expect(pasted).toEqual(["one:@/up/n.txt "]));
    await idle();
    expect(seen).toHaveLength(1);
  });

  it("gives the terminal the keyboard at the drop, not when the upload ends", async () => {
    let release: () => void = () => {};
    setUploadTransport(() => new Promise<TransportResponse>((res) => (release = () => res(okAnswer(answered("n.txt"))))));
    mountRig();
    at("ta-one").focus();
    await fire(at("bar-two"), "drop", fakeDt({ types: ["Files"], files: [txt()] }));
    expect(document.activeElement).toBe(at("ta-two"));
    expect(pasted).toEqual([]);
    // The reader goes on elsewhere meanwhile: the end of the upload takes nothing from them.
    at("ta-one").focus();
    release();
    await until(() => expect(pasted).toEqual(["two:@/up/n.txt "]));
    expect(document.activeElement).toBe(at("ta-one"));
  });

  it("a second drop during an upload is taken, and written after the first", async () => {
    const gates: Array<() => void> = [];
    setUploadTransport((r) => new Promise<TransportResponse>((res) => gates.push(() => res(okAnswer(answered(nameOf(r)))))));
    mountRig();
    await fire(at("ta-one"), "drop", fakeDt({ types: ["Files"], files: [txt("a.txt")] }));
    await fire(at("ta-one"), "drop", fakeDt({ types: ["Files"], files: [txt("b.txt")] }));
    expect(peekToasts()).toEqual([]);
    gates[0]();
    await until(() => expect(gates).toHaveLength(2));
    gates[1]();
    await until(() => expect(pasted).toEqual(["one:@/up/a.txt ", "one:@/up/b.txt "]));
  });

  it("two pictures and one file over 32 MiB: the two are written together, the one is refused by name", async () => {
    mountRig();
    await fire(at("ta-one"), "drop", fakeDt({ types: ["Files"], files: [png("a.png"), oversize("big.bin"), png("b.png")] }));
    await until(() => expect(pasted).toEqual(["one:/up/a.png /up/b.png "]));
    expect(peekToasts().map((t) => t.msg)).toEqual(["big.bin: Over the 32 MiB per-file limit."]);
  });

  it("a folder is named and left out; the files beside it are taken", async () => {
    mountRig();
    await fire(at("ta-one"), "drop", fakeDt({ types: ["Files"], files: [txt()], folders: ["src"] }));
    await until(() => expect(pasted).toEqual(["one:@/up/n.txt "]));
    expect(peekToasts().map((t) => t.msg)).toEqual(["src is a folder. Choose its files, or send a zip."]);
    expect(seen).toHaveLength(1);
  });

  it("a server refusal is a toast that names the file, and nothing is written", async () => {
    setUploadTransport(async () => ({ status: 415, statusText: "x", text: JSON.stringify({ detail: "not a picture" }) }));
    mountRig();
    await fire(at("ta-one"), "drop", fakeDt({ types: ["Files"], files: [png()] }));
    await until(() => expect(peekToasts().map((t) => t.msg)).toEqual(["p.png: not a picture"]));
    await idle();
    expect(pasted).toEqual([]);
  });

  it("leaving the panel does not stop the upload: the file is written, and a toast says so", async () => {
    let release: () => void = () => {};
    let signal: AbortSignal | undefined;
    setUploadTransport((r) => {
      signal = r.signal;
      return new Promise<TransportResponse>((res) => (release = () => res(okAnswer(answered("n.txt")))));
    });
    mountRig();
    await fire(at("ta-one"), "drop", fakeDt({ types: ["Files"], files: [txt()] }));
    act(() => root!.unmount());
    root = null;
    expect(signal?.aborted).toBe(false);
    release();
    await until(() => expect(pasted).toEqual(["one:@/up/n.txt "]));
    await until(() => expect(peekToasts().map((t) => t.msg)).toEqual(["n.txt is on the prompt. Type your message, then send."]));
    expect(said).toEqual([]);
  });

  it("one that a target inside took is left to it; a drag of text is no drop of files", async () => {
    mountRig();
    for (const type of ["dragover", "drop"]) at("own-one").addEventListener(type, (e) => e.preventDefault());
    await fire(at("own-one"), "dragover", fakeDt({ types: ["Files"], files: [png()] }));
    expect(hints()).toEqual([]);
    await fire(at("own-one"), "drop", fakeDt({ types: ["Files"], files: [png()] }));
    const text = fakeDt({ types: ["text/plain"], text: "x" });
    expect((await fire(at("bar-one"), "dragover", text)).defaultPrevented).toBe(false);
    expect((await fire(at("bar-one"), "drop", text)).defaultPrevented).toBe(false);
    await idle();
    expect(seen).toEqual([]);
  });
});

describe("the note under a dragged file", () => {
  const dt = (): DataTransfer => fakeDt({ types: ["Files"], files: [png()] });

  it("is on the pane under the pointer alone, and stays while the pointer goes over its parts", async () => {
    mountRig();
    await fire(at("pane-one"), "dragenter", dt());
    await fire(at("pane-one"), "dragover", dt());
    expect(hints()).toEqual(["pane-one"]);
    await fire(at("bar-one"), "dragenter", dt());
    await fire(at("pane-one"), "dragleave", dt());
    expect(hints()).toEqual(["pane-one"]);
    await fire(at("pane-two"), "dragenter", dt());
    await fire(at("bar-one"), "dragleave", dt());
    await fire(at("pane-two"), "dragover", dt());
    expect(hints()).toEqual(["pane-two"]);
  });

  it("goes when the drag is gone without a leave: what was under the pointer was taken off the page", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    try {
      mountRig();
      await fire(at("pane-one"), "dragenter", dt());
      await fire(at("pane-one"), "dragover", dt());
      act(() => void vi.advanceTimersByTime(DRAG_GONE_MS - 100));
      // A pointer that rests goes on reporting.
      await fire(at("pane-one"), "dragover", dt());
      act(() => void vi.advanceTimersByTime(DRAG_GONE_MS - 100));
      expect(hints()).toEqual(["pane-one"]);
      act(() => void vi.advanceTimersByTime(200));
      expect(hints()).toEqual([]);
    } finally {
      vi.useRealTimers();
    }
  });

  it("goes with the drop, and with the end of the drag", async () => {
    mountRig();
    await fire(at("pane-one"), "dragenter", dt());
    await fire(at("pane-one"), "dragover", dt());
    await fire(at("bar-one"), "drop", dt());
    expect(hints()).toEqual([]);
    await until(() => expect(pasted).toHaveLength(1));
    await fire(at("pane-one"), "dragover", dt());
    expect(hints()).toEqual(["pane-one"]);
    await fire(document.body, "dragend", dt());
    expect(hints()).toEqual([]);
  });
});
