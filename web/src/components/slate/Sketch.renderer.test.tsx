// @vitest-environment jsdom
// Several diagrams on one page share ONE renderer frame (the only one that runs
// mermaid): made when the first diagram asks, sandboxed exactly like a diagram's
// own frame, replaced when it does not start or does not answer, and gone with
// the last diagram.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render } from "@testing-library/react";
import Sketch from "./Sketch";
import { DRAW_DEADLINE_MS, RENDERER_START_MS } from "./sketchRenderer";

const PROTOCOL = "kb-sketch/1";
const RENDERER = 'iframe[src="/sketch.html#renderer"]';
const renderers = (): HTMLIFrameElement[] => [...document.querySelectorAll<HTMLIFrameElement>(RENDERER)];
interface Sent {
  type: string;
  render: number;
  source: string;
}

/** A message from a frame's window, as this page receives it. */
function says(from: Window | null, data: Record<string, unknown>): void {
  act(() => {
    window.dispatchEvent(new MessageEvent("message", { data: { type: PROTOCOL, ...data }, source: from }));
  });
}
/** Everything this page posts to `frame` from now on. */
function listen(frame: HTMLIFrameElement): Sent[] {
  const got: Sent[] = [];
  vi.spyOn(frame.contentWindow!, "postMessage").mockImplementation((message: unknown) => {
    got.push(message as Sent);
  });
  return got;
}
function pass(ms: number): void {
  act(() => {
    vi.advanceTimersByTime(ms);
  });
}
/** Diagrams with these sources: their frames, and what each frame is sent. */
function mount(...sources: string[]) {
  const view = render(
    <>
      {sources.map((s) => (
        <Sketch key={s} source={s} />
      ))}
    </>,
  );
  // Each diagram posts its source to its frame as it mounts, and jsdom delivers a
  // posted message in a `setImmediate`, which the fake clock holds and counts as a
  // timer. Delivered here, so that every timer counted later is the renderer's.
  pass(0);
  const frames = [...view.container.querySelectorAll("iframe")];
  return { ...view, windows: frames.map((f) => f.contentWindow), got: frames.map(listen) };
}
/** The page's current renderer frame: its window, and the jobs it is sent. */
function current(): { win: Window | null; jobs: Sent[] } {
  expect(renderers()).toHaveLength(1);
  const [frame] = renderers();
  return { win: frame.contentWindow, jobs: listen(frame) };
}
const UP = { type: PROTOCOL, renderer: true };
const DOWN = { type: PROTOCOL, renderer: false };
const START_FAILURES: Array<[name: string, fail: (win: Window | null) => void]> = [
  ["reports a failed load", (win) => says(win, { failed: true })],
  ["never reports ready", () => pass(RENDERER_START_MS)],
];

let idleTimers = 0;
beforeEach(() => {
  vi.useFakeTimers();
  idleTimers = vi.getTimerCount();
});

afterEach(async () => {
  cleanup();
  await Promise.resolve();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe("diagrams of one page", () => {
  it("five diagrams make one renderer frame, and each gets its own drawing back", async () => {
    const names = ["a", "b", "c", "d", "e"];
    const { container, windows, got, rerender } = mount(...names);
    expect(windows).toHaveLength(5);
    // Nothing is loaded for diagrams whose frames have not come up yet.
    expect(renderers()).toHaveLength(0);

    for (const w of windows) says(w, { want: true });
    const { win, jobs } = current();
    const [frame] = renderers();
    expect(frame.getAttribute("sandbox")).toBe("allow-scripts");
    expect(container.contains(frame)).toBe(false);
    // No diagram is told there is a renderer before there is one.
    expect(got.flat()).toEqual([]);
    says(win, { ready: true });
    for (const g of got) expect(g).toEqual([UP]);

    for (const [i, w] of windows.entries()) says(w, { draw: 1, source: names[i], theme: "dark", width: 600 });
    // One at a time: the next is sent when the one before it is answered.
    for (const [i, name] of names.entries()) {
      expect(jobs.map((j) => j.source)).toEqual(names.slice(0, i + 1));
      expect(jobs[i]).toEqual({ type: PROTOCOL, render: jobs[i].render, source: name, theme: "dark", width: 600 });
      says(win, { rendered: jobs[i].render, svg: `<svg>${name}</svg>` });
      expect(got[i].at(-1)).toEqual({ type: PROTOCOL, drawn: 1, svg: `<svg>${name}</svg>` });
    }
    expect(new Set(jobs.map((j) => j.render)).size).toBe(5);
    // The svg text never becomes part of this page.
    expect(document.querySelector("svg")).toBeNull();
    // Every timer went with its answer. jsdom has one of its own here, the next frame it draws (1/60 s);
    // the renderer's are tens of seconds, so one left behind is still counted.
    pass(20);
    expect(vi.getTimerCount()).toBe(idleTimers);

    // Another set of diagrams in the same commit: the renderer that is up is used again.
    rerender(<Sketch key="f" source="f" />);
    await Promise.resolve();
    const next = container.querySelector("iframe")!;
    const answers = listen(next);
    says(next.contentWindow, { want: true });
    expect(renderers()).toEqual([frame]);
    expect(answers).toEqual([UP]);
  });

  it("only the renderer's own window can answer", () => {
    const { windows, got } = mount("a");
    says(windows[0], { want: true });
    const { win, jobs } = current();
    // A diagram's frame cannot pass for the renderer.
    says(windows[0], { rendered: 1, svg: "<svg/>" });
    expect(got[0]).toEqual([]);
    says(win, { ready: true });
    says(windows[0], { draw: 1, source: "a" });
    says(windows[0], { rendered: jobs[0].render, svg: "<svg/>" });
    // Nor can the renderer answer a job it was not given.
    says(win, { rendered: jobs[0].render + 1, svg: "<svg/>" });
    expect(got[0]).toEqual([UP]);
  });

  it.each(START_FAILURES)("a renderer that %s fails the ones waiting, and the next diagram that asks gets a new one", (_name, fail) => {
    const { windows, got } = mount("a", "b");
    says(windows[0], { want: true });
    const first = current();
    pass(RENDERER_START_MS - 1);
    expect(got[0]).toEqual([]);
    expect(renderers()).toHaveLength(1);
    fail(first.win);
    expect(renderers()).toHaveLength(0);
    expect(got).toEqual([[DOWN], []]);
    expect(vi.getTimerCount()).toBe(idleTimers);

    says(windows[1], { want: true });
    const second = current();
    expect(second.win).not.toBe(first.win);
    // The discarded frame coming up late is nobody's renderer.
    says(first.win, { ready: true });
    expect(got).toEqual([[DOWN], []]);
    says(second.win, { ready: true });
    // The one that was failed is served as well.
    expect(got).toEqual([[DOWN, UP], [UP]]);
  });
});

// The frame has an opaque origin, so what it asks for itself travels without cookies
// and a login proxy refuses it. This page asks instead, and hands the text over.
describe("the renderer's script", () => {
  const answer = (body: string, type = "application/javascript; charset=utf-8", ok = true): Response =>
    ({ ok, headers: new Headers({ "content-type": type }), text: async () => body }) as unknown as Response;
  const settled = (): Promise<unknown> => vi.advanceTimersByTimeAsync(0);
  afterEach(() => vi.unstubAllGlobals());

  it("is fetched by this page when the frame asks, and handed to that frame only", async () => {
    const fetched = vi.fn(async (_url: string) => answer("var mermaid"));
    vi.stubGlobal("fetch", fetched);
    const { windows, got } = mount("a");
    says(windows[0], { want: true });
    const { win, jobs } = current();
    // A diagram's own frame gets nothing for asking.
    says(windows[0], { load: true });
    expect(fetched).not.toHaveBeenCalled();
    says(win, { load: true });
    await settled();
    expect(fetched).toHaveBeenCalledTimes(1);
    // An ordinary request of this page, with its cookies.
    expect(fetched.mock.calls[0]).toEqual([expect.stringContaining("mermaid.min")]);
    expect(jobs).toEqual([{ type: PROTOCOL, code: "var mermaid" }]);
    // Ready is the frame's word, not the download's.
    expect(got[0]).toEqual([]);
    says(win, { ready: true });
    expect(got[0]).toEqual([UP]);
    expect(document.querySelector("script")).toBeNull();
  });

  const REFUSED: Array<[name: string, get: () => Promise<Response>]> = [
    ["a login page", async () => answer("<h1>log in</h1>", "text/html")],
    ["an error", async () => answer("no", undefined, false)],
    ["no answer", async () => Promise.reject(new TypeError("Failed to fetch"))],
  ];
  it.each(REFUSED)("%s in its place fails the ones waiting at once", async (_name, get) => {
    vi.stubGlobal("fetch", vi.fn(get));
    const { windows, got } = mount("a");
    says(windows[0], { want: true });
    const { win, jobs } = current();
    says(win, { load: true });
    await settled();
    expect(jobs).toEqual([]);
    expect(got[0]).toEqual([DOWN]);
    expect(renderers()).toHaveLength(0);
    expect(vi.getTimerCount()).toBe(idleTimers);
  });

  it("arriving after its frame was given up on changes nothing for the next one", async () => {
    let arrive: (r: Response) => void = () => {};
    vi.stubGlobal("fetch", vi.fn(() => new Promise<Response>((resolve) => (arrive = resolve))));
    const { windows, got } = mount("a");
    says(windows[0], { want: true });
    const first = current();
    says(first.win, { load: true });
    pass(RENDERER_START_MS);
    expect(got[0]).toEqual([DOWN]);
    says(windows[0], { want: true });
    const second = current();
    arrive(answer("late"));
    await settled();
    expect(first.jobs).toEqual([]);
    expect(second.jobs).toEqual([]);
    expect(renderers().map((f) => f.contentWindow)).toEqual([second.win]);
  });
});

describe("a drawing that never comes", () => {
  /** Two diagrams, the renderer up, the first one's drawing in progress and the second's queued. */
  function drawing() {
    const view = mount("hangs", "fine");
    for (const w of view.windows) says(w, { want: true });
    const first = current();
    says(first.win, { ready: true });
    for (const [i, w] of view.windows.entries()) says(w, { draw: 1, source: ["hangs", "fine"][i] });
    expect(first.jobs.map((j) => j.source)).toEqual(["hangs"]);
    return { ...view, first };
  }

  it("fails alone, and the next one is drawn by a new frame", () => {
    const { got, first } = drawing();
    pass(DRAW_DEADLINE_MS - 1);
    expect(got).toEqual([[UP], [UP]]);
    pass(1);
    expect(got[0]).toEqual([UP, { type: PROTOCOL, drawn: 1, error: "The diagram took too long to draw." }]);
    expect(got[1]).toEqual([UP]);
    const second = current();
    expect(second.win).not.toBe(first.win);
    says(second.win, { ready: true });
    expect(second.jobs.map((j) => j.source)).toEqual(["fine"]);
    says(second.win, { rendered: second.jobs[0].render, svg: "<svg/>" });
    expect(got[1].at(-1)).toEqual({ type: PROTOCOL, drawn: 1, svg: "<svg/>" });
    expect(got[0]).toHaveLength(2);
    expect(vi.getTimerCount()).toBe(idleTimers);
  });

  it("an answer from the discarded frame after the deadline changes nothing", () => {
    const { got, first } = drawing();
    pass(DRAW_DEADLINE_MS);
    const second = current();
    says(second.win, { ready: true });
    const before = structuredClone(got);
    says(first.win, { rendered: first.jobs[0].render, svg: "<svg/>" });
    // Not even under the number of the job now in progress.
    says(first.win, { rendered: second.jobs[0].render, svg: "<svg/>" });
    says(first.win, { failed: true });
    expect(got).toEqual(before);
    expect(renderers().map((f) => f.contentWindow)).toEqual([second.win]);
  });

  it("jobs still queued when the new frame does not start are answered with the failure", () => {
    const { got } = drawing();
    pass(DRAW_DEADLINE_MS);
    pass(RENDERER_START_MS);
    expect(got[1]).toEqual([UP, { type: PROTOCOL, drawn: 1, error: "The diagram renderer did not load." }]);
    expect(renderers()).toHaveLength(0);
    expect(vi.getTimerCount()).toBe(idleTimers);
  });
});

describe("the last diagram to go", () => {
  it("takes a renderer that is still starting with it", async () => {
    const { windows, unmount } = mount("a");
    says(windows[0], { want: true });
    expect(vi.getTimerCount()).toBe(idleTimers + 1);
    unmount();
    await Promise.resolve();
    expect(renderers()).toHaveLength(0);
    expect(vi.getTimerCount()).toBe(idleTimers);
  });

  it("takes the drawing in progress with it, but not while another diagram is left", async () => {
    const { windows, rerender, unmount } = mount("a", "b");
    for (const w of windows) says(w, { want: true });
    const { win, jobs } = current();
    says(win, { ready: true });
    for (const w of windows) says(w, { draw: 1, source: "x" });
    // The same keyed list with the first one gone.
    rerender(<>{[<Sketch key="b" source="b" />]}</>);
    await Promise.resolve();
    expect(renderers()).toHaveLength(1);
    expect(jobs).toHaveLength(1);
    expect(vi.getTimerCount()).toBe(idleTimers + 1);
    unmount();
    await Promise.resolve();
    expect(renderers()).toHaveLength(0);
    expect(vi.getTimerCount()).toBe(idleTimers);
  });
});
