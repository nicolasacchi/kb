// @vitest-environment jsdom
// CVRICH1 - figures for `mermaid` and `svg` fences: which fences are figures, which svg sources
// can be drawn, the svg image (themed, namespaced, never DOM of this page), the Source toggle and
// the find's hold on it, the lazily mounted sandboxed frame and the theme it is handed, and the
// slate board's use of the same frame staying byte for byte what it was.

import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, waitFor } from "@testing-library/react";
import type { CSSProperties, ReactElement } from "react";
import { THEME_APPLIED_EVENT } from "@kb/ui/themes/apply";
import Sketch from "../../components/slate/Sketch";
import { ConvFigure, figureKindOf, FRAME_READY_MS, SVG_MAX_BYTES, svgDrawable, type FigureKind } from "./ConvFigure";

const DARK: Record<string, string> = {
  "--kbcv-bg": "#101010",
  "--kbcv-fg": "#eeeeee",
  "--kbcv-accent": "#8a7fff",
  "--kbcv-dim": "#aaaaaa",
  "--kbcv-hair": "#333333",
  "--kbcv-tint": "#1a1a1a",
  "--kbcv-ansi-1": "#ff5555",
  "--kbcv-ansi-2": "#55ff55",
  "--kbcv-ansi-3": "#ffff55",
  "--kbcv-ansi-6": "#55ffff",
  // --kbcv-ansi-5 is left out on purpose: the name it feeds must be skipped.
};
const LIGHT: Record<string, string> = { ...DARK, "--kbcv-bg": "#fafafa", "--kbcv-fg": "#111111" };

const CIRCLE = '<svg viewBox="0 0 10 10"><script>alert(1)</script><circle fill="var(--accent)" r="4"/></svg>';
const GRAPH = "graph TD; A-->B";
const PROTOCOL = "kb-sketch/1";
const PREFIX = "data:image/svg+xml;charset=utf-8,";

/** A figure inside a stand-in for the view's root, which is where the palette lives. */
function fig(kind: FigureKind, source: string, opts: { force?: boolean; vars?: Record<string, string> } = {}): ReactElement {
  return (
    <div className="kb-convview" style={(opts.vars ?? DARK) as CSSProperties}>
      <ConvFigure kind={kind} source={source} forceSource={opts.force}>
        <pre data-testid="body">{source}</pre>
      </ConvFigure>
    </div>
  );
}

const q = <T extends HTMLElement = HTMLElement>(id: string): T | null => document.querySelector<T>(`[data-testid="${id}"]`);

/** The svg document the image was given. */
function drawn(): string {
  const src = q("convfig-img")?.getAttribute("src") ?? "";
  expect(src.startsWith(PREFIX)).toBe(true);
  return decodeURIComponent(src.slice(PREFIX.length));
}

/** A message from the sketch frame, as the parent sees it. */
function fromFrame(frame: HTMLIFrameElement, data: unknown): void {
  act(() => {
    window.dispatchEvent(new MessageEvent("message", { data, source: frame.contentWindow }));
  });
}

class FakeIO {
  static all: FakeIO[] = [];
  observed: Element[] = [];
  disconnected = false;
  constructor(readonly cb: IntersectionObserverCallback) {
    FakeIO.all.push(this);
  }
  observe(el: Element): void {
    this.observed.push(el);
  }
  unobserve(): void {}
  disconnect(): void {
    this.disconnected = true;
  }
  takeRecords(): IntersectionObserverEntry[] {
    return [];
  }
  fire(isIntersecting: boolean): void {
    act(() => {
      this.cb([{ isIntersecting, target: this.observed[0] } as IntersectionObserverEntry], this as unknown as IntersectionObserver);
    });
  }
}

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  FakeIO.all = [];
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("figureKindOf", () => {
  it("names the two figure languages in any case and nothing else", () => {
    expect(figureKindOf("mermaid")).toBe("mermaid");
    expect(figureKindOf("Mermaid")).toBe("mermaid");
    expect(figureKindOf("svg")).toBe("svg");
    expect(figureKindOf("SVG")).toBe("svg");
    for (const lang of ["", "ts", "xml", "svgx", "mermaid2", "html"]) expect(figureKindOf(lang), lang).toBeNull();
  });
});

describe("svgDrawable", () => {
  it("accepts an svg document, with or without a prolog", () => {
    expect(svgDrawable('<svg viewBox="0 0 10 10"><rect/></svg>')).toBe(true);
    expect(svgDrawable("\n  <svg><g/></svg>\n")).toBe(true);
    expect(svgDrawable('<?xml version="1.0" encoding="UTF-8"?>\n<!-- a <svg/> in a comment -->\n<svg xmlns="http://www.w3.org/2000/svg"></svg>')).toBe(true);
    expect(
      svgDrawable('<!DOCTYPE svg PUBLIC "-//W3C//DTD SVG 1.1//EN" "http://www.w3.org/Graphics/SVG/1.1/DTD/svg11.dtd">\n<svg\n  width="4"></svg>'),
    ).toBe(true);
    // A quoted "/>" is a value, not the end of the tag.
    expect(svgDrawable('<svg data-note="/>"><g/></svg>')).toBe(true);
  });

  it("refuses what is not an svg document it can draw", () => {
    expect(svgDrawable("graph TD; A-->B")).toBe(false);
    expect(svgDrawable("<div><svg></svg></div>")).toBe(false);
    expect(svgDrawable("<svgfoo></svgfoo>")).toBe(false);
    expect(svgDrawable("see <svg></svg>")).toBe(false);
    // A self-closing root has nothing to draw.
    expect(svgDrawable("<svg/>")).toBe(false);
    expect(svgDrawable('<svg viewBox="0 0 1 1" />')).toBe(false);
    // The root tag never closes.
    expect(svgDrawable('<svg viewBox="0 0 1 1')).toBe(false);
    // An internal subset can declare entities.
    expect(svgDrawable('<!DOCTYPE svg [<!ENTITY a "aaaa">]><svg></svg>')).toBe(false);
  });

  it("caps the source at SVG_MAX_BYTES of UTF-8", () => {
    const wrap = (body: string): string => `<svg>${body}</svg>`;
    const room = SVG_MAX_BYTES - wrap("").length;
    expect(svgDrawable(wrap("a".repeat(room)))).toBe(true);
    expect(svgDrawable(wrap("a".repeat(room + 1)))).toBe(false);
    // Fewer characters than the cap, more bytes than it.
    expect(svgDrawable(wrap("\u00e9".repeat(Math.floor(room / 2) + 1)))).toBe(false);
    expect(svgDrawable(wrap("\u00e9".repeat(Math.floor(room / 2))))).toBe(true);
  });
});

describe("an svg figure", () => {
  it("is an image of the themed source, never markup of this page", () => {
    render(fig("svg", CIRCLE));
    const root = q("convfig")!;
    expect(root.getAttribute("data-kind")).toBe("svg");
    const img = q<HTMLImageElement>("convfig-img")!;
    expect(img.tagName).toBe("IMG");
    expect(img.getAttribute("alt")).toBe("svg figure");
    expect(img.getAttribute("decoding")).toBe("async");
    const doc = drawn();
    // One style, the first child of the root, which gained the namespace it lacked.
    expect(doc.startsWith('<svg viewBox="0 0 10 10" xmlns="http://www.w3.org/2000/svg"><style>')).toBe(true);
    expect(doc.split("<style>").length).toBe(2);
    // The original markup follows it untouched.
    expect(doc.endsWith('</style><script>alert(1)</script><circle fill="var(--accent)" r="4"/></svg>')).toBe(true);
    // The palette, from the view's own colours.
    const style = doc.slice(doc.indexOf("<style>"), doc.indexOf("</style>"));
    expect(style).toContain("--fg:#eeeeee;");
    expect(style).toContain("--muted:#aaaaaa;");
    expect(style).toContain("--border:#333333;");
    expect(style).toContain("--surface:#1a1a1a;");
    expect(style).toContain("--accent:#8a7fff;");
    expect(style).toContain("--success:#55ff55;");
    expect(style).toContain("--warning:#ffff55;");
    expect(style).toContain("--error:#ff5555;");
    for (const n of [1, 2, 3, 4, 5]) expect(style, `--c${n}`).toContain(`--c${n}:`);
    expect(style).toContain("svg{color:#eeeeee}");
    // A name whose colour the view does not define is left out, not written empty.
    expect(style).not.toContain("--c6");
    // Nothing of the source became an element here.
    expect(document.querySelector("script")).toBeNull();
    expect(document.querySelector("circle")).toBeNull();
    expect(document.querySelector('svg[viewBox="0 0 10 10"]')).toBeNull();
    expect(q("body")).toBeNull();
  });

  it("keeps a namespace the source already names and drops whitespace before the prolog", () => {
    render(fig("svg", '\n<?xml version="1.0"?>\n<svg xmlns="http://www.w3.org/2000/svg" width="4"><g/></svg>'));
    const doc = drawn();
    expect(doc.startsWith('<?xml version="1.0"?>\n<svg xmlns="http://www.w3.org/2000/svg" width="4"><style>')).toBe(true);
    expect(doc.split("xmlns=").length).toBe(2);
  });

  it("follows the view when its colours change", async () => {
    const r = render(fig("svg", CIRCLE));
    expect(drawn()).toContain("--fg:#eeeeee;");
    // The view's root restyles (the terminal's palette landing), with no event of its own.
    r.rerender(fig("svg", CIRCLE, { vars: LIGHT }));
    await waitFor(() => expect(drawn()).toContain("--fg:#111111;"));
    // The app theme is applied.
    r.rerender(fig("svg", CIRCLE, { vars: DARK }));
    act(() => {
      window.dispatchEvent(new Event(THEME_APPLIED_EVENT));
    });
    expect(drawn()).toContain("--fg:#eeeeee;");
  });

  it("the Source toggle swaps the image for the code body and back", () => {
    render(fig("svg", CIRCLE));
    const toggle = q("convfig-source")!;
    expect(toggle.textContent).toBe("Source");
    expect(toggle.getAttribute("aria-pressed")).toBe("false");
    fireEvent.click(toggle);
    expect(toggle.getAttribute("aria-pressed")).toBe("true");
    expect(q("convfig-img")).toBeNull();
    expect(q("body")?.textContent).toBe(CIRCLE);
    fireEvent.click(toggle);
    expect(toggle.getAttribute("aria-pressed")).toBe("false");
    expect(q("convfig-img")).not.toBeNull();
    expect(q("body")).toBeNull();
  });

  it("find holds the source open, and the stored mode comes back after it", () => {
    const r = render(fig("svg", CIRCLE));
    expect(q("convfig-img")).not.toBeNull();
    r.rerender(fig("svg", CIRCLE, { force: true }));
    const toggle = q("convfig-source")!;
    expect(q("body")).not.toBeNull();
    expect(q("convfig-img")).toBeNull();
    expect(toggle.getAttribute("aria-pressed")).toBe("true");
    expect(toggle.getAttribute("aria-disabled")).toBe("true");
    expect(toggle.getAttribute("title")).toBe("Held open by find");
    // A click while held does nothing, now or later.
    fireEvent.click(toggle);
    expect(q("body")).not.toBeNull();
    r.rerender(fig("svg", CIRCLE));
    expect(q("convfig-img")).not.toBeNull();
    expect(q("body")).toBeNull();
    expect(q("convfig-source")!.hasAttribute("aria-disabled")).toBe(false);
    // A mode the reader chose survives a hold too.
    fireEvent.click(q("convfig-source")!);
    r.rerender(fig("svg", CIRCLE, { force: true }));
    r.rerender(fig("svg", CIRCLE));
    expect(q("body")).not.toBeNull();
    expect(q("convfig-source")!.getAttribute("aria-pressed")).toBe("true");
  });

  it("a source that is not a drawable svg shows the code body, with Copy and no toggle", () => {
    render(fig("svg", "<p>not a figure</p>"));
    expect(q("convfig")).not.toBeNull();
    expect(q("body")?.textContent).toBe("<p>not a figure</p>");
    expect(q("convfig-img")).toBeNull();
    expect(q("convfig-source")).toBeNull();
    expect(q("convfig-expand")).toBeNull();
    expect(q("convfig-copy")).not.toBeNull();
  });

  it("a source that cannot be encoded shows the code body instead of failing", () => {
    const cut = '<svg viewBox="0 0 1 1"><text>\ud83d</text></svg>';
    expect(svgDrawable(cut)).toBe(true);
    render(fig("svg", cut));
    expect(q("body")).not.toBeNull();
    expect(q("convfig-img")).toBeNull();
    expect(q("convfig-source")).toBeNull();
  });

  it("an image that does not decode gives way to the code body", () => {
    render(fig("svg", '<svg viewBox="0 0 1 1"><g></svg>'));
    fireEvent.error(q("convfig-img")!);
    expect(q("body")).not.toBeNull();
    expect(q("convfig-img")).toBeNull();
    expect(q("convfig-source")).toBeNull();
  });

  it("Copy copies the source and says so", async () => {
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
    render(fig("svg", CIRCLE));
    const btn = q("convfig-copy")!;
    expect(btn.getAttribute("aria-label")).toBe("Copy source");
    expect(btn.querySelector("svg")).not.toBeNull();
    const status = q("convfig-copied")!;
    expect(status.getAttribute("role")).toBe("status");
    expect(status.textContent).toBe("");
    fireEvent.click(btn);
    await waitFor(() => expect(status.textContent).toBe("Copied"));
    expect(writeText).toHaveBeenCalledWith(CIRCLE);
  });
});

describe("a mermaid figure", () => {
  it("mounts the sandboxed frame only once it has been on screen, and keeps it", () => {
    vi.stubGlobal("IntersectionObserver", FakeIO);
    render(fig("mermaid", GRAPH));
    expect(q("convfig")!.getAttribute("data-kind")).toBe("mermaid");
    expect(document.querySelector("iframe")).toBeNull();
    expect(q("convfig-wait")).not.toBeNull();
    const io = FakeIO.all[0];
    expect(io.observed.length).toBe(1);
    expect(io.observed[0]).toBe(q("convfig"));
    io.fire(false);
    expect(document.querySelector("iframe")).toBeNull();
    io.fire(true);
    const frame = document.querySelector("iframe")!;
    expect(frame.getAttribute("sandbox")).toBe("allow-scripts");
    expect(frame.getAttribute("src")).toBe("/sketch.html");
    expect(frame.getAttribute("title")).toBe("mermaid diagram");
    expect(q("convfig-frame")!.contains(frame)).toBe(true);
    expect(q("convfig-wait")).toBeNull();
    expect(io.disconnected).toBe(true);
    // Source mode hides the frame without unmounting it: the same frame is there on the way back.
    fireEvent.click(q("convfig-source")!);
    expect(q("body")?.textContent).toBe(GRAPH);
    expect(q("convfig-frame")!.hasAttribute("data-off")).toBe(true);
    expect(document.querySelector("iframe")).toBe(frame);
    fireEvent.click(q("convfig-source")!);
    expect(q("body")).toBeNull();
    expect(q("convfig-frame")!.hasAttribute("data-off")).toBe(false);
    expect(document.querySelector("iframe")).toBe(frame);
  });

  it("mounts at once where there is no IntersectionObserver", () => {
    render(fig("mermaid", GRAPH));
    expect(document.querySelector("iframe")).not.toBeNull();
  });

  it("hands the frame the view's appearance, and the new one when it changes", () => {
    const r = render(fig("mermaid", GRAPH));
    const frame = document.querySelector("iframe")!;
    const post = vi.spyOn(frame.contentWindow!, "postMessage").mockImplementation(() => {});
    fromFrame(frame, { type: PROTOCOL, ready: true });
    expect(post).toHaveBeenLastCalledWith({ type: PROTOCOL, source: GRAPH, theme: "dark" }, "*");
    post.mockClear();
    r.rerender(fig("mermaid", GRAPH, { vars: LIGHT }));
    act(() => {
      window.dispatchEvent(new Event(THEME_APPLIED_EVENT));
    });
    expect(post).toHaveBeenLastCalledWith({ type: PROTOCOL, source: GRAPH, theme: "light" }, "*");
    expect(document.querySelector("iframe")).toBe(frame);
  });

  it("Expand lifts the height cap and puts it back", () => {
    render(fig("mermaid", GRAPH));
    const frame = document.querySelector("iframe")!;
    fromFrame(frame, { type: PROTOCOL, height: 5000 });
    expect(frame.style.height).toBe("480px");
    const expand = q("convfig-expand")!;
    expect(expand.getAttribute("aria-pressed")).toBe("false");
    fireEvent.click(expand);
    expect(expand.getAttribute("aria-pressed")).toBe("true");
    expect(frame.style.height).toBe("1600px");
    fireEvent.click(expand);
    expect(frame.style.height).toBe("480px");
  });

  it("find holds the source open over the diagram", () => {
    const r = render(fig("mermaid", GRAPH, { force: true }));
    expect(q("body")).not.toBeNull();
    expect(q("convfig-source")!.getAttribute("aria-disabled")).toBe("true");
    expect(q("convfig-frame")!.hasAttribute("data-off")).toBe(true);
    r.rerender(fig("mermaid", GRAPH));
    expect(q("body")).toBeNull();
    expect(q("convfig-frame")!.hasAttribute("data-off")).toBe(false);
  });
});

describe("a mermaid figure whose frame does not load", () => {
  const NOTE = "Diagram not drawn: the drawing frame did not load.";
  const pass = (ms: number): void => {
    act(() => {
      vi.advanceTimersByTime(ms);
    });
  };

  it("shows the source with a note once the frame has been silent for the deadline", () => {
    vi.useFakeTimers();
    render(fig("mermaid", GRAPH));
    const frame = document.querySelector("iframe")!;
    pass(FRAME_READY_MS - 1);
    expect(q("convfig-unavailable")).toBeNull();
    expect(q("body")).toBeNull();
    pass(1);
    expect(q("convfig-unavailable")?.textContent).toBe(NOTE);
    expect(q("body")?.textContent).toBe(GRAPH);
    const toggle = q("convfig-source")!;
    expect(toggle.getAttribute("aria-pressed")).toBe("true");
    expect(toggle.getAttribute("aria-disabled")).toBe("true");
    expect(toggle.getAttribute("title")).toBe("The drawing frame did not load");
    // The note comes before the source it explains.
    expect(q("convfig-unavailable")!.compareDocumentPosition(q("body")!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    // A click cannot bring back a diagram that is not there; the frame stays for a late answer.
    fireEvent.click(toggle);
    expect(q("body")).not.toBeNull();
    expect(document.querySelector("iframe")).toBe(frame);
    expect(q("convfig-frame")!.hasAttribute("data-off")).toBe(true);
  });

  it("a late ready drops the note and returns to the mode the reader had chosen", () => {
    vi.useFakeTimers();
    render(fig("mermaid", GRAPH));
    const frame = document.querySelector("iframe")!;
    pass(FRAME_READY_MS);
    expect(q("convfig-unavailable")).not.toBeNull();
    fromFrame(frame, { type: PROTOCOL, ready: true });
    expect(q("convfig-unavailable")).toBeNull();
    expect(q("body")).toBeNull();
    expect(q("convfig-frame")!.hasAttribute("data-off")).toBe(false);
    expect(document.querySelector("iframe")).toBe(frame);
    const toggle = q("convfig-source")!;
    expect(toggle.getAttribute("aria-pressed")).toBe("false");
    expect(toggle.hasAttribute("aria-disabled")).toBe(false);
    // And the toggle works again.
    fireEvent.click(toggle);
    expect(q("body")).not.toBeNull();
    expect(q("convfig-unavailable")).toBeNull();
  });

  it("a late ready leaves the reader in Source mode when that was their choice", () => {
    vi.useFakeTimers();
    render(fig("mermaid", GRAPH));
    const frame = document.querySelector("iframe")!;
    fireEvent.click(q("convfig-source")!);
    pass(FRAME_READY_MS);
    expect(q("convfig-unavailable")).not.toBeNull();
    fromFrame(frame, { type: PROTOCOL, ready: true });
    expect(q("convfig-unavailable")).toBeNull();
    expect(q("body")).not.toBeNull();
    expect(q("convfig-source")!.getAttribute("aria-pressed")).toBe("true");
    expect(q("convfig-source")!.hasAttribute("aria-disabled")).toBe(false);
  });

  it("a frame that was ready in time is never called unavailable", () => {
    vi.useFakeTimers();
    render(fig("mermaid", GRAPH));
    const frame = document.querySelector("iframe")!;
    pass(FRAME_READY_MS - 1);
    fromFrame(frame, { type: PROTOCOL, ready: true });
    pass(FRAME_READY_MS * 3);
    expect(q("convfig-unavailable")).toBeNull();
    expect(q("body")).toBeNull();
    expect(q("convfig-source")!.hasAttribute("aria-disabled")).toBe(false);
  });

  it("the deadline runs from the frame's mount, not from the figure's", () => {
    vi.useFakeTimers();
    vi.stubGlobal("IntersectionObserver", FakeIO);
    render(fig("mermaid", GRAPH));
    pass(FRAME_READY_MS * 2);
    expect(document.querySelector("iframe")).toBeNull();
    expect(q("convfig-unavailable")).toBeNull();
    expect(q("convfig-wait")).not.toBeNull();
    FakeIO.all[0].fire(true);
    expect(document.querySelector("iframe")).not.toBeNull();
    pass(FRAME_READY_MS - 1);
    expect(q("convfig-unavailable")).toBeNull();
    pass(1);
    expect(q("convfig-unavailable")).not.toBeNull();
  });

  it("an svg figure has no frame and never shows the note", () => {
    vi.useFakeTimers();
    render(fig("svg", CIRCLE));
    pass(FRAME_READY_MS * 2);
    expect(q("convfig-unavailable")).toBeNull();
    expect(q("convfig-img")).not.toBeNull();
  });
});

describe("Sketch reports what the frame said", () => {
  it("ready once, however often the frame says it, and drawn on every height report", () => {
    const onState = vi.fn();
    const { container } = render(<Sketch source={GRAPH} onState={onState} />);
    const frame = container.querySelector("iframe")!;
    const post = vi.spyOn(frame.contentWindow!, "postMessage").mockImplementation(() => {});
    expect(onState).not.toHaveBeenCalled();
    fromFrame(frame, { type: PROTOCOL, ready: true });
    fromFrame(frame, { type: PROTOCOL, ready: true });
    expect(onState.mock.calls).toEqual([["ready"]]);
    // Each ready is still answered with the source, and the message is unchanged by the prop.
    expect(post).toHaveBeenCalledTimes(2);
    expect(JSON.stringify(post.mock.calls[1][0])).toBe(JSON.stringify({ type: PROTOCOL, source: GRAPH }));
    fromFrame(frame, { type: PROTOCOL, height: 120 });
    fromFrame(frame, { type: PROTOCOL, height: 140 });
    expect(onState.mock.calls).toEqual([["ready"], ["drawn"], ["drawn"]]);
    // A message that is not the frame's own is not a report.
    act(() => {
      window.dispatchEvent(new MessageEvent("message", { data: { type: PROTOCOL, ready: true }, source: window }));
    });
    expect(onState).toHaveBeenCalledTimes(3);
  });
});

describe("Sketch without a theme (the slate board)", () => {
  it("renders the frame it always did and sends a message of exactly type and source", () => {
    const { container } = render(<Sketch source={GRAPH} seq={7} />);
    const frame = container.querySelector("iframe")!;
    expect(frame.className).toBe("slate-sketch__frame");
    expect(frame.parentElement!.className).toBe("slate-sketch");
    expect(frame.getAttribute("sandbox")).toBe("allow-scripts");
    expect(frame.getAttribute("title")).toBe("sketch #7");
    expect(frame.style.height).toBe("48px");
    const post = vi.spyOn(frame.contentWindow!, "postMessage").mockImplementation(() => {});
    fromFrame(frame, { type: PROTOCOL, ready: true });
    expect(post).toHaveBeenCalledTimes(1);
    const [msg, target] = post.mock.calls[0] as unknown as [Record<string, unknown>, string];
    expect(JSON.stringify(msg)).toBe(JSON.stringify({ type: PROTOCOL, source: GRAPH }));
    expect(target).toBe("*");
    fromFrame(frame, { type: PROTOCOL, height: 5000 });
    expect(frame.style.height).toBe("480px");
    fromFrame(frame, { type: PROTOCOL, height: 10 });
    expect(frame.style.height).toBe("48px");
  });
});
