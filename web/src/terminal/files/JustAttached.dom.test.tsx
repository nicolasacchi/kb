// @vitest-environment jsdom
// PICPREVIEW - "Just attached": the picture that was uploaded a moment ago, on the right panel and in the phone's dock.
import { act, cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
const focus = vi.hoisted(() => ({ askFocus: vi.fn() }));
vi.mock("../focusIntent", async (orig) => ({ ...(await orig<typeof import("../focusIntent")>()), askFocus: focus.askFocus }));
import { AttachStatus } from "../attach/AttachStatus";
import { answered, idle, okAnswer, until } from "../attach/attach.testkit";
import { attachFiles } from "../attach/attach";
import { pressEnter, sendKey, sendText, type Drive } from "../phone/driveApi";
import { ATTACHED_PICTURE_MAX } from "./picturePreview";
import type { TransportResponse } from "./filesApi";
import { media, mountIn } from "./filesTab.testkit";
import { JustAttachedCard, JustAttachedLine } from "./JustAttached";
import { noteAttached, useJustAttached, useWantAttached } from "./justAttachedStore";
import { resetRecent } from "./recentStore";
import { cancelUploads, resetUploads, setUploadTransport } from "./uploadRunner";

const PRE = "0123456789ab-";
const TYPES: Record<string, string> = { png: "image/png", pdf: "application/pdf" };
const file = (name: string): File => new File([new Uint8Array(4)], name, { type: TYPES[name.split(".").pop()!] });
const drive = (harness = "claude"): Drive => ({ termId: "t1", harness, viewer: null, confirm: async () => true });

let reads: Array<[string, RequestInit | undefined]>;
let fileAnswer: () => Response;
/** Ends the upload that runs. */
let land: Array<(r?: TransportResponse) => void>;

const upload = (names: string[], harness = "claude"): void => void act(() => void attachFiles("t1", names.map(file), { harness }));
async function landNext(name: string): Promise<void> {
  await until(() => expect(land.length).toBeGreaterThan(0));
  await act(async () => land.shift()!(okAnswer({ ...answered(name), path: `/run/up/${PRE}${name}` })));
}
const card = (): HTMLElement | null => screen.queryByTestId("just-attached");
const selectTab = vi.fn();
const show = (harness = "claude") => mountIn({ harness, selectTab }, <JustAttachedCard mediaOptions={media} />);

beforeEach(() => {
  reads = [];
  land = [];
  fileAnswer = () => new Response(new Uint8Array(8), { status: 200 });
  focus.askFocus.mockClear();
  selectTab.mockClear();
  setUploadTransport(
    (r) =>
      new Promise((res, no) => {
        land.push((answer) => res(answer ?? { status: 415, statusText: "", text: JSON.stringify({ detail: "refused" }) }));
        r.signal?.addEventListener("abort", () => no(new DOMException("aborted", "AbortError")));
      }),
  );
  vi.stubGlobal(
    "fetch",
    vi.fn(async (u: string, init?: RequestInit) => {
      if (!String(u).includes("/file?")) return new Response("{}", { status: 200 });
      reads.push([String(u), init]);
      return fileAnswer();
    }),
  );
});
afterEach(() => {
  cleanup();
  resetUploads();
  resetRecent();
  setUploadTransport(undefined);
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe.each(["claude", "omp", "bash"])("the card, with %s", (harness) => {
  it("shows the picture once it is uploaded, read with the intent header, and takes no focus", async () => {
    show(harness);
    const at = document.createElement("input");
    document.body.append(at);
    at.focus();
    upload(["shot.png"], harness);
    await until(() => expect(land).toHaveLength(1));
    expect(card()).toBeNull();
    await landNext("shot.png");
    await waitFor(() => expect(card()?.querySelector("img")?.getAttribute("src")).toBe("blob:good"));
    expect(card()!.textContent).toBe("Just attachedshot.pngShow in Files");
    expect(reads.map(([u]) => u)).toEqual([`/api/terms/t1/file?root=up&path=${PRE}shot.png`]);
    expect(new Headers(reads[0][1]?.headers).get("X-Kb-Intent")).toBe("terminal");
    expect(document.activeElement).toBe(at);
    expect(selectTab).not.toHaveBeenCalled();
    at.remove();
  });

  it("goes when the message is sent, and not before", async () => {
    show(harness);
    act(() => noteAttached("t1", [{ path: `/up/${PRE}a.png`, bytes: 4 }]));
    await act(async () => void (await sendText(drive(harness), "words", { enter: false, toPrompt: true })));
    expect(card()).not.toBeNull();
    await act(async () => void (await sendText(drive(harness), "words", { enter: true })));
    expect(card()).toBeNull();
  });
});

describe("the card", () => {
  it("several at once: only when all are through, the newest, and how many more", async () => {
    show();
    upload(["a.png", "n.pdf", "b.png", "c.png"]);
    for (const name of ["a.png", "n.pdf", "b.png"]) {
      await landNext(name);
      expect(card()).toBeNull();
    }
    await landNext("c.png");
    await until(() => expect(card()).not.toBeNull());
    expect(card()!.textContent).toContain("c.png+2 more");
  });

  it("another file, a refused upload and a cancelled one show nothing", async () => {
    show();
    upload(["n.pdf"]);
    await landNext("n.pdf");
    upload(["bad.png"]);
    await until(() => expect(land).toHaveLength(1));
    await act(async () => land.shift()!());
    upload(["off.png"]);
    await until(() => expect(land).toHaveLength(1));
    act(() => cancelUploads("t1"));
    await idle();
    expect(card()).toBeNull();
    expect(reads).toEqual([]);
  });

  it("does not go by itself", async () => {
    vi.useFakeTimers();
    show();
    act(() => noteAttached("t1", [{ path: `/up/${PRE}a.png`, bytes: 4 }]));
    await act(async () => void (await vi.advanceTimersByTimeAsync(3_600_000)));
    expect(card()).not.toBeNull();
  });

  it.each([
    ["Enter on its own", async () => pressEnter(drive())],
    ["the Enter key of the key bar", async () => void (await sendKey(drive(), "Enter"))],
  ])("%s sends the message too; another terminal's does not", async (_what, send) => {
    show();
    act(() => noteAttached("t1", [{ path: `/up/${PRE}a.png`, bytes: 4 }]));
    await act(async () => pressEnter({ ...drive(), termId: "t2" }));
    expect(card()).not.toBeNull();
    await act(send);
    expect(card()).toBeNull();
  });

  it("Close closes it; a mouse press leaves the keyboard where it is, a key gives it to the terminal", () => {
    show();
    const put = () => act(() => noteAttached("t1", [{ path: `/up/${PRE}a.png`, bytes: 4 }]));
    put();
    const close = (): HTMLElement => screen.getByRole("button", { name: "Close the preview" });
    expect(fireEvent.pointerDown(close())).toBe(false);
    expect(fireEvent.mouseDown(close())).toBe(false);
    fireEvent.click(close());
    expect(card()).toBeNull();
    expect(focus.askFocus).not.toHaveBeenCalled();
    put();
    close().focus();
    fireEvent.click(close());
    expect(card()).toBeNull();
    expect(focus.askFocus).toHaveBeenCalledWith("t1");
  });

  it("Show in Files opens the tab, asks for the list and goes", () => {
    const Want = () => <output data-testid="want">{useWantAttached("t1") ?? "none"}</output>;
    mountIn(
      { selectTab },
      <>
        <JustAttachedCard mediaOptions={media} />
        <Want />
      </>,
    );
    act(() => noteAttached("t1", [{ path: `/up/${PRE}a.png`, bytes: 4 }]));
    fireEvent.click(screen.getByRole("button", { name: "Show in Files" }));
    expect(selectTab).toHaveBeenCalledWith("files");
    expect(card()).toBeNull();
    expect(screen.getByTestId("want").textContent).toBe("look");
  });

  it("one over the limit is not loaded, and one that cannot be drawn says so", async () => {
    show();
    act(() => noteAttached("t1", [{ path: `/up/${PRE}a.png`, bytes: ATTACHED_PICTURE_MAX + 1 }]));
    expect(card()!.textContent).toContain("This picture is too large for a preview.");
    await idle();
    expect(reads).toEqual([]);
    fileAnswer = () => new Response("{}", { status: 404 });
    act(() => noteAttached("t1", [{ path: `/up/${PRE}b.png`, bytes: 4 }]));
    await waitFor(() => expect(card()!.textContent).toContain("This picture cannot be shown here."));
    expect(card()!.querySelector("img")).toBeNull();
  });

  it("a name is text", () => {
    show();
    act(() => noteAttached("t1", [{ path: `/up/${PRE}<b>x<b>\u202e.png`, bytes: 4 }]));
    expect(card()!.querySelector("b")).toBeNull();
    expect(card()!.textContent).toContain("<b>x<b>\\u{202e}.png");
  });

  it("the picture's bytes are given back when it goes", async () => {
    const revoked = vi.fn();
    mountIn({}, <JustAttachedCard mediaOptions={{ ...media, revokeObjectURL: revoked }} />);
    act(() => noteAttached("t1", [{ path: `/up/${PRE}a.png`, bytes: 4 }]));
    await waitFor(() => expect(card()!.querySelector("img")).not.toBeNull());
    expect(revoked).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId("just-attached-close"));
    expect(revoked).toHaveBeenCalledWith("blob:good");
  });
});

describe("the phone's dock", () => {
  const line = (): HTMLElement | null => screen.queryByTestId("just-attached-line");

  it.each(["claude", "omp"])("with %s the picture stands where the upload was shown, until it is closed", async (harness) => {
    mountIn({ harness }, <AttachStatus termId="t1" inFlow />);
    upload(["a.png", "b.png"], harness);
    await landNext("a.png");
    expect(line()).toBeNull();
    expect(screen.getByTestId("kb-attach-status")).toBeTruthy();
    await landNext("b.png");
    await until(() => expect(line()).not.toBeNull());
    expect(screen.queryByTestId("kb-attach-status")).toBeNull();
    expect(line()!.textContent).toContain("b.png+1 more");
    fireEvent.click(screen.getByRole("button", { name: "Close the preview" }));
    expect(line()).toBeNull();
  });

  it("the line has the small picture", async () => {
    const Line = () => {
      const just = useJustAttached("t1");
      return just === null ? null : <JustAttachedLine termId="t1" just={just} mediaOptions={media} />;
    };
    mountIn({}, <Line />);
    act(() => noteAttached("t1", [{ path: `/up/${PRE}a.png`, bytes: 4 }]));
    await waitFor(() => expect(line()!.querySelector("img")?.getAttribute("src")).toBe("blob:good"));
  });

  it("over the terminal of a computer there is none, and none while the agent asks", () => {
    const { rerender } = mountIn({}, <AttachStatus termId="t1" />);
    act(() => noteAttached("t1", [{ path: `/up/${PRE}a.png`, bytes: 4 }]));
    expect(line()).toBeNull();
    rerender(<AttachStatus termId="t1" inFlow asks />);
    expect(line()).toBeNull();
    rerender(<AttachStatus termId="t1" inFlow />);
    expect(line()).not.toBeNull();
  });
});
