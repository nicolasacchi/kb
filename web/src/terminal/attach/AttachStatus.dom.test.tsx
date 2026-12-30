// @vitest-environment jsdom
// ATTACH - the chip of the upload that runs, and the guard of a drop beside the terminal.

import { act } from "react";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { TransportRequest, TransportResponse } from "../files/filesApi";
import { resetRecent } from "../files/recentStore";
import { resetUploads, setUploadTransport } from "../files/uploadRunner";
import { fakeDt } from "../upload.testkit";
import { AttachStatus } from "./AttachStatus";
import { attachFiles } from "./attach";
import { answered, okAnswer, until } from "./attach.testkit";
import { useDropGuard } from "./useDropGuard";

const file = (name: string): File => new File([new Uint8Array(100)], name, { type: "application/pdf" });

afterEach(() => {
  cleanup();
  resetUploads();
  resetRecent();
  setUploadTransport(undefined);
  vi.unstubAllGlobals();
});

describe("AttachStatus", () => {
  it("shows the file, how far it is and how many wait; announces the file alone; goes away at the end", async () => {
    const sent: Array<{ r: TransportRequest; end: () => void }> = [];
    setUploadTransport((r) => new Promise<TransportResponse>((res) => sent.push({ r, end: () => res(okAnswer(answered("x.pdf", "pdf"))) })));
    vi.stubGlobal("fetch", vi.fn(async () => new Response("{}", { status: 200 })));
    render(<AttachStatus termId="t1" />);
    expect(screen.queryByTestId("kb-attach-status")).toBeNull();
    act(() => void attachFiles("t1", [file("report.pdf"), file("b.pdf"), file("c.pdf")], { harness: "claude" }));
    const chip = (): string => screen.getByTestId("kb-attach-status").querySelector(".kb-attach__what")!.textContent!;
    expect(chip()).toBe("report.pdf, 0 %");
    expect(screen.getByTestId("kb-attach-wait").textContent).toBe("2 more wait");
    await until(() => expect(sent).toHaveLength(1));
    const live = screen.getByRole("status");
    act(() => sent[0].r.onProgress?.(42, 100));
    expect(chip()).toBe("report.pdf, 42 %");
    expect(live.textContent).toBe("Uploading report.pdf");
    sent[0].end();
    await until(() => expect(sent).toHaveLength(2));
    expect(chip()).toBe("b.pdf, 0 %");
    expect(screen.getByTestId("kb-attach-wait").textContent).toBe("1 more waits");
    expect(screen.getByRole("status").textContent).toBe("Uploading b.pdf");
    sent[1].end();
    await until(() => expect(sent).toHaveLength(3));
    sent[2].end();
    await until(() => expect(screen.queryByTestId("kb-attach-status")).toBeNull());
  });

  it("Cancel ends this one and those that wait, and takes no focus on the press", async () => {
    const signals: AbortSignal[] = [];
    setUploadTransport((r) => {
      signals.push(r.signal!);
      return new Promise<TransportResponse>((_, no) => r.signal!.addEventListener("abort", () => no(new DOMException("aborted", "AbortError"))));
    });
    const wrote = vi.fn(async () => new Response("{}", { status: 200 }));
    vi.stubGlobal("fetch", wrote);
    render(<AttachStatus termId="t1" inFlow />);
    let end: unknown;
    act(() => void attachFiles("t1", [file("a.pdf"), file("b.pdf")], { harness: "claude" }).then((r) => (end = r)));
    await until(() => expect(signals).toHaveLength(1));
    const cancel = screen.getByTestId("kb-attach-cancel");
    expect(fireEvent.pointerDown(cancel)).toBe(false);
    expect(fireEvent.mouseDown(cancel)).toBe(false);
    fireEvent.click(cancel);
    await until(() => expect(end).toEqual({ written: [], uploaded: [], failed: 0 }));
    expect(signals).toHaveLength(1);
    expect(signals[0].aborted).toBe(true);
    expect(wrote).not.toHaveBeenCalled();
    expect(screen.queryByTestId("kb-attach-status")).toBeNull();
  });
});

describe("useDropGuard", () => {
  function Page() {
    useDropGuard();
    return (
      <div>
        <div data-testid="beside" />
        <div data-testid="target" onDragOver={(e) => e.preventDefault()} />
      </div>
    );
  }
  const drag = (id: string, type: string, dt: DataTransfer): Event => {
    const ev = new Event(type, { bubbles: true, cancelable: true });
    Object.defineProperty(ev, "dataTransfer", { value: dt });
    act(() => void screen.getByTestId(id).dispatchEvent(ev));
    return ev;
  };

  it("a file nobody took is refused; a target's own drag, and one of text, are left alone", () => {
    const { unmount } = render(<Page />);
    const beside = fakeDt({ types: ["Files"] });
    expect(drag("beside", "dragover", beside).defaultPrevented).toBe(true);
    expect(beside.dropEffect).toBe("none");
    expect(drag("beside", "drop", fakeDt({ types: ["Files"] })).defaultPrevented).toBe(true);
    const taken = fakeDt({ types: ["Files"] });
    drag("target", "dragover", taken);
    expect(taken.dropEffect).toBeUndefined();
    expect(drag("beside", "dragover", fakeDt({ types: ["text/plain"] })).defaultPrevented).toBe(false);
    unmount();
    const ev = new Event("dragover", { bubbles: true, cancelable: true });
    Object.defineProperty(ev, "dataTransfer", { value: fakeDt({ types: ["Files"] }) });
    document.body.dispatchEvent(ev);
    expect(ev.defaultPrevented).toBe(false);
  });
});
