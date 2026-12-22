// @vitest-environment jsdom
// Several diagrams on one page share ONE renderer frame (the only one that loads
// mermaid): made when the first diagram asks, sandboxed exactly like a diagram's
// own frame, and kept when a diagram goes away.
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render } from "@testing-library/react";
import Sketch from "./Sketch";

const PROTOCOL = "kb-sketch/1";
const RENDERER = 'iframe[src="/sketch.html#renderer"]';
const renderers = (): HTMLIFrameElement[] => [...document.querySelectorAll<HTMLIFrameElement>(RENDERER)];

/** A message from `frame`, as this page receives it. Flushes what it sets off. */
async function says(frame: HTMLIFrameElement, data: Record<string, unknown>): Promise<void> {
  await act(async () => {
    window.dispatchEvent(new MessageEvent("message", { data: { type: PROTOCOL, ...data }, source: frame.contentWindow }));
    await new Promise((resolve) => setTimeout(resolve, 0));
  });
}
function listen(frame: HTMLIFrameElement): unknown[] {
  const got: unknown[] = [];
  vi.spyOn(frame.contentWindow!, "postMessage").mockImplementation((message: unknown) => {
    got.push(message);
  });
  return got;
}

afterEach(() => {
  cleanup();
  for (const f of renderers()) f.remove();
});

describe("diagrams of one page", () => {
  it("five diagrams make one renderer frame, and each gets its own drawing back", async () => {
    const names = ["a", "b", "c", "d", "e"];
    const { container, unmount } = render(
      <>
        {names.map((n) => (
          <Sketch key={n} source={n} />
        ))}
      </>,
    );
    const frames = [...container.querySelectorAll("iframe")];
    expect(frames).toHaveLength(5);
    // Nothing is loaded for diagrams whose frames have not come up yet.
    expect(renderers()).toHaveLength(0);
    const got = frames.map(listen);

    for (const f of frames) await says(f, { want: true });
    expect(renderers()).toHaveLength(1);
    const renderer = renderers()[0];
    expect(renderer.getAttribute("sandbox")).toBe("allow-scripts");
    expect(container.contains(renderer)).toBe(false);
    // No diagram is told there is a renderer before there is one.
    expect(got.flat()).toEqual([]);

    const jobs = listen(renderer) as Array<{ render: number; source: string; theme: string; width: number }>;
    await says(renderer, { ready: true });
    for (const g of got) expect(g).toEqual([{ type: PROTOCOL, renderer: true }]);

    for (const [i, f] of frames.entries()) await says(f, { draw: 1, source: names[i], theme: "dark", width: 600 });
    expect(jobs.map((j) => j.source)).toEqual(names);
    expect(jobs[0]).toEqual({ type: PROTOCOL, render: jobs[0].render, source: "a", theme: "dark", width: 600 });
    expect(new Set(jobs.map((j) => j.render)).size).toBe(5);
    for (const j of [...jobs].reverse()) await says(renderer, { rendered: j.render, svg: `<svg>${j.source}</svg>` });
    for (const [i, g] of got.entries()) {
      expect(g.at(-1)).toEqual({ type: PROTOCOL, drawn: 1, svg: `<svg>${names[i]}</svg>` });
    }
    // The svg text never becomes part of this page.
    expect(document.querySelector("svg")).toBeNull();

    // Scrolled away and back: the renderer that is up is used again.
    unmount();
    const again = render(<Sketch source="f" />);
    const frame = again.container.querySelector("iframe")!;
    const answers = listen(frame);
    await says(frame, { want: true });
    expect(renderers()).toEqual([renderer]);
    expect(answers).toEqual([{ type: PROTOCOL, renderer: true }]);
  });

  it("only the renderer's own window can answer", async () => {
    const { container } = render(<Sketch source="a" />);
    const frame = container.querySelector("iframe")!;
    const got = listen(frame);
    await says(frame, { want: true });
    const renderer = renderers()[0];
    // A diagram's frame cannot pass for the renderer.
    await says(frame, { rendered: 1, svg: "<svg/>" });
    expect(got).toEqual([]);
    await says(renderer, { ready: true });
    expect(got).toEqual([{ type: PROTOCOL, renderer: true }]);
  });

  it("a renderer that failed to load is replaced when the next diagram asks, and serves the ones left waiting", async () => {
    const { container } = render(
      <>
        <Sketch source="a" />
        <Sketch source="b" />
      </>,
    );
    const [a, b] = [...container.querySelectorAll("iframe")];
    const [gotA, gotB] = [listen(a), listen(b)];
    await says(a, { want: true });
    const failed = renderers()[0];
    await says(failed, { failed: true });
    expect(renderers()).toHaveLength(0);
    expect(gotA).toEqual([]);
    await says(b, { want: true });
    expect(renderers()).toHaveLength(1);
    expect(renderers()[0]).not.toBe(failed);
    await says(renderers()[0], { ready: true });
    expect(gotA).toEqual([{ type: PROTOCOL, renderer: true }]);
    expect(gotB).toEqual([{ type: PROTOCOL, renderer: true }]);
  });
});
