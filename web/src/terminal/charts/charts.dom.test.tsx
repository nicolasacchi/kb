// @vitest-environment jsdom
//
// TERMUI — the chart kit through the real components: each chart's accessible
// name, what an unknown or empty reading draws, and the tally's legend.
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import type { RunState } from "../hub/runState";
import { Meter, RingGauge, RunTally, Sparkline, StackedBar, StateRibbon, TickTrail } from "./index";

const counts = (o: Partial<Record<RunState, number>> = {}): Record<RunState, number> => ({
  needs: 0,
  working: 0,
  stalled: 0,
  idle: 0,
  starting: 0,
  ended: 0,
  ...o,
});

const attrs = (root: ParentNode, selector: string, name: string): (string | null)[] =>
  [...root.querySelectorAll(selector)].map((e) => e.getAttribute(name));

const titles = (root: ParentNode): (string | null)[] => [...root.querySelectorAll("title")].map((e) => e.textContent);

afterEach(cleanup);

describe("Meter", () => {
  it("is an image named by its label, filled to the value", () => {
    render(<Meter value={64} label="Context 64%" tone="warn" />);
    const meter = screen.getByRole("img", { name: "Context 64%" });
    expect(meter.getAttribute("data-tone")).toBe("warn");
    expect(meter.hasAttribute("data-empty")).toBe(false);
    expect(meter.querySelector(".kb-chart__fill")?.getAttribute("width")).toBe("64");
  });

  it("clamps the fill to the track", () => {
    const { rerender } = render(<Meter value={140} label="m" />);
    expect(screen.getByRole("img", { name: "m" }).querySelector(".kb-chart__fill")?.getAttribute("width")).toBe("100");
    rerender(<Meter value={-5} label="m" />);
    expect(screen.getByRole("img", { name: "m" }).querySelector(".kb-chart__fill")?.getAttribute("width")).toBe("0");
  });

  it("an unknown value is an empty track, marked as empty", () => {
    render(<Meter value={null} label="Context unknown" className="rail-meter" />);
    const meter = screen.getByRole("img", { name: "Context unknown" });
    expect(meter.hasAttribute("data-empty")).toBe(true);
    expect(meter.querySelector(".kb-chart__track")).not.toBeNull();
    expect(meter.querySelector(".kb-chart__fill")).toBeNull();
    expect(meter.classList.contains("rail-meter")).toBe(true);
  });
});

describe("RingGauge", () => {
  it("is an image named by its label with the children centred inside", () => {
    render(
      <RingGauge value={50} label="Context 50%">
        50%
      </RingGauge>,
    );
    const ring = screen.getByRole("img", { name: "Context 50%" });
    expect(within(ring).getByText("50%")).toBeTruthy();
    expect(ring.querySelector("svg")?.getAttribute("width")).toBe("40");
    // Half the circle is stroked: the dash and the gap are the same length.
    const [dash, gap] = (ring.querySelector(".kb-chart__ring-arc")?.getAttribute("stroke-dasharray") ?? "").split(" ");
    expect(Number(dash)).toBeGreaterThan(0);
    expect(dash).toBe(gap);
  });

  it("an unknown value draws the track only", () => {
    render(<RingGauge value={null} label="Context unknown" size={24} />);
    const ring = screen.getByRole("img", { name: "Context unknown" });
    expect(ring.hasAttribute("data-empty")).toBe(true);
    expect(ring.querySelector(".kb-chart__ring-track")).not.toBeNull();
    expect(ring.querySelector(".kb-chart__ring-arc")).toBeNull();
    expect(ring.querySelector("svg")?.getAttribute("width")).toBe("24");
  });

  it("a zero value draws no arc (not a dot)", () => {
    render(<RingGauge value={0} label="Context 0%" />);
    expect(screen.getByRole("img", { name: "Context 0%" }).querySelector(".kb-chart__ring-arc")).toBeNull();
  });
});

describe("Sparkline", () => {
  const pairs = (svg: Element): string[] => (svg.querySelector("polyline")?.getAttribute("points") ?? "").split(" ");

  it("is an image named by its label: a line over the values with a dot on the last", () => {
    render(<Sparkline values={[1, 3, 2]} label="Context over time" />);
    const svg = screen.getByRole("img", { name: "Context over time" });
    expect(svg.getAttribute("width")).toBe("96");
    expect(svg.getAttribute("height")).toBe("24");
    const pts = pairs(svg);
    expect(pts).toHaveLength(3);
    const dot = svg.querySelector("circle");
    expect(`${dot?.getAttribute("cx")},${dot?.getAttribute("cy")}`).toBe(pts[2]);
  });

  it("fewer than two values is a flat baseline, marked as empty", () => {
    const { rerender } = render(<Sparkline values={[]} label="s" />);
    for (const values of [[], [7], [Number.NaN, 7]]) {
      rerender(<Sparkline values={values} label="s" />);
      const svg = screen.getByRole("img", { name: "s" });
      expect(svg.hasAttribute("data-empty")).toBe(true);
      expect(svg.querySelector("polyline")).toBeNull();
      expect(svg.querySelector("circle")).toBeNull();
      expect(svg.querySelector("line")).not.toBeNull();
    }
  });

  it("a series that never moves is one flat line at a finite height", () => {
    render(<Sparkline values={[5, 5, 5]} label="flat" />);
    const ys = pairs(screen.getByRole("img", { name: "flat" })).map((p) => Number(p.split(",")[1]));
    expect(ys).toHaveLength(3);
    expect(Number.isFinite(ys[0])).toBe(true);
    expect(new Set(ys).size).toBe(1);
  });
});

describe("StackedBar", () => {
  const segments = [
    { id: "in", label: "Input", value: 1200, tone: "accent" as const },
    { id: "out", label: "Output", value: 0, tone: "ok" as const },
    { id: "cache", label: "Cache", value: 300, tone: "mute" as const },
    { id: "bad", label: "Bad", value: Number.NaN, tone: "err" as const },
  ];

  it("is an image named by its label with one titled segment per positive value", () => {
    render(<StackedBar segments={segments} label="Tokens by kind" />);
    const bar = screen.getByRole("img", { name: "Tokens by kind" });
    expect(titles(bar)).toEqual(["Input: 1,200", "Cache: 300"]);
    expect(attrs(bar, ".kb-chart__seg", "data-tone")).toEqual(["accent", "mute"]);
    // Segments stand on the surface, not on a track.
    expect(bar.querySelector(".kb-chart__track")).toBeNull();
    const [a, b] = attrs(bar, ".kb-chart__seg", "width").map(Number);
    expect((a ?? 0) / (b ?? 1)).toBeCloseTo(4, 1);
    // No legend unless asked for.
    expect(screen.queryByRole("list")).toBeNull();
  });

  it("with legend, lists label and value for the drawn segments in order", () => {
    render(<StackedBar segments={segments} label="Tokens by kind" legend />);
    const items = within(screen.getByRole("list")).getAllByRole("listitem");
    expect(items.map((li) => li.textContent)).toEqual(["Input 1,200", "Cache 300"]);
    expect(items.map((li) => li.getAttribute("data-tone"))).toEqual(["accent", "mute"]);
  });

  it("all-zero segments are an empty track with no legend", () => {
    const { container } = render(
      <StackedBar segments={segments.map((s) => ({ ...s, value: 0 }))} label="Tokens by kind" legend />,
    );
    const bar = screen.getByRole("img", { name: "Tokens by kind" });
    expect(bar.querySelector(".kb-chart__track")).not.toBeNull();
    expect(bar.querySelector(".kb-chart__seg")).toBeNull();
    expect(screen.queryByRole("list")).toBeNull();
    expect(container.querySelector(".kb-chart--stack")?.hasAttribute("data-empty")).toBe(true);
  });
});

describe("StateRibbon", () => {
  it("is an image named by its label with one titled rect per span in the window", () => {
    render(
      <StateRibbon
        label="Last 8 minutes"
        from={1000}
        to={1480}
        spans={[
          { run: "working", from: 1000, to: 1240 },
          { run: "needs", from: 1240, to: 1250 },
          { run: "idle", from: 5000, to: 6000 },
        ]}
      />,
    );
    const ribbon = screen.getByRole("img", { name: "Last 8 minutes" });
    expect(attrs(ribbon, ".kb-chart__seg", "data-run")).toEqual(["working", "needs"]);
    expect(titles(ribbon)).toEqual(["working, 4m", "needs you, 10s"]);
    // Half the window, then the next ten seconds right after it.
    expect(attrs(ribbon, ".kb-chart__seg", "x")).toEqual(["0", "120"]);
    expect(attrs(ribbon, ".kb-chart__seg", "width")).toEqual(["120", "5"]);
    expect(ribbon.getAttribute("preserveAspectRatio")).toBe("none");
  });

  it("no spans, or a window with no length, is the empty track", () => {
    const { rerender } = render(<StateRibbon label="r" from={0} to={60} spans={[]} />);
    for (const [from, to] of [
      [0, 60],
      [60, 60],
      [Number.NaN, 60],
    ] as const) {
      const spans = from === 0 ? [] : [{ run: "working" as const, from: 0, to: 60 }];
      rerender(<StateRibbon label="r" from={from} to={to} spans={spans} />);
      const ribbon = screen.getByRole("img", { name: "r" });
      expect(ribbon.hasAttribute("data-empty")).toBe(true);
      expect(ribbon.querySelector(".kb-chart__track")).not.toBeNull();
      expect(ribbon.querySelector(".kb-chart__seg")).toBeNull();
    }
  });
});

describe("TickTrail", () => {
  const ticks = (n: number) => Array.from({ length: n }, (_, i) => ({ id: `t${i}`, label: `tool ${i}` }));

  it("is an image named by its label with one titled tick each, newest last", () => {
    render(
      <TickTrail
        label="Recent tools"
        ticks={[
          { id: "a", label: "Read" },
          { id: "b", label: "Bash", tone: "err" },
        ]}
      />,
    );
    const trail = screen.getByRole("img", { name: "Recent tools" });
    expect(titles(trail)).toEqual(["Read", "Bash"]);
    expect(attrs(trail, ".kb-chart__tick", "data-tone")).toEqual(["mute", "err"]);
    const [x0, x1] = attrs(trail, ".kb-chart__tick", "x").map(Number);
    expect(x1).toBeGreaterThan(x0 ?? Number.POSITIVE_INFINITY);
  });

  it("shows only the last 24", () => {
    render(<TickTrail label="Recent tools" ticks={ticks(30)} />);
    const shown = titles(screen.getByRole("img", { name: "Recent tools" }));
    expect(shown).toHaveLength(24);
    expect(shown[0]).toBe("tool 6");
    expect(shown[23]).toBe("tool 29");
  });

  it("no ticks is an empty, still named, image", () => {
    render(<TickTrail label="Recent tools" ticks={[]} />);
    const trail = screen.getByRole("img", { name: "Recent tools" });
    expect(trail.hasAttribute("data-empty")).toBe(true);
    expect(trail.querySelector(".kb-chart__tick")).toBeNull();
  });
});

describe("RunTally", () => {
  it("draws and lists only the non-zero states, in attention order", () => {
    const { container } = render(<RunTally counts={counts({ ended: 1, working: 3, needs: 2 })} />);
    const bar = screen.getByRole("img", { name: "Terminals by state" });
    expect(attrs(bar, ".kb-chart__seg", "data-run")).toEqual(["needs", "working", "ended"]);
    expect(titles(bar)).toEqual(["needs you: 2", "working: 3", "ended: 1"]);
    // Segments stand on the surface, not on a track.
    expect(bar.querySelector(".kb-chart__track")).toBeNull();
    const legend = screen.getByRole("list");
    expect(attrs(legend, ".kb-chart__entry", "data-run")).toEqual(["needs", "working", "ended"]);
    const text = (selector: string) => [...legend.querySelectorAll(selector)].map((e) => e.textContent);
    expect(text(".kb-chart__word")).toEqual(["needs you", "working", "ended"]);
    expect(text(".kb-chart__count")).toEqual(["2", "3", "1"]);
    // Without onPick the entries are text, not controls.
    expect(screen.queryAllByRole("button")).toEqual([]);
    expect(container.querySelector(".kb-chart--tally")?.hasAttribute("data-empty")).toBe(false);
  });

  it("uses the caller's label for the bar", () => {
    render(<RunTally counts={counts({ idle: 4 })} label="This project by state" />);
    expect(screen.getByRole("img", { name: "This project by state" })).toBeTruthy();
  });

  it("with onPick, each entry is a toggle button that reports its state", () => {
    const onPick = vi.fn();
    render(<RunTally counts={counts({ stalled: 1, working: 3, needs: 2 })} picked="working" onPick={onPick} />);
    const buttons = screen.getAllByRole("button");
    expect(buttons.map((b) => b.getAttribute("data-run"))).toEqual(["needs", "working", "stalled"]);
    expect(buttons.map((b) => b.getAttribute("type"))).toEqual(["button", "button", "button"]);
    expect(buttons.map((b) => b.getAttribute("aria-pressed"))).toEqual(["false", "true", "false"]);
    // The word and the count name the button once (the mark does not repeat the word).
    expect(screen.getByRole("button", { name: "working 3" })).toBe(buttons[1]);
    fireEvent.click(screen.getByRole("button", { name: "needs you 2" }));
    fireEvent.click(screen.getByRole("button", { name: "stalled 1" }));
    expect(onPick.mock.calls).toEqual([["needs"], ["stalled"]]);
  });

  it("no pick means no entry is pressed", () => {
    render(<RunTally counts={counts({ working: 1, idle: 2 })} onPick={() => {}} />);
    expect(screen.getAllByRole("button").map((b) => b.getAttribute("aria-pressed"))).toEqual(["false", "false"]);
  });

  it("an all-zero tally is an empty track and nothing else", () => {
    const { container } = render(<RunTally counts={counts()} onPick={() => {}} />);
    const bar = screen.getByRole("img", { name: "Terminals by state" });
    expect(bar.querySelector(".kb-chart__track")).not.toBeNull();
    expect(bar.querySelector(".kb-chart__seg")).toBeNull();
    expect(screen.queryByRole("list")).toBeNull();
    expect(screen.queryAllByRole("button")).toEqual([]);
    expect(container.querySelector(".kb-chart--tally")?.hasAttribute("data-empty")).toBe(true);
  });
});

describe("hostile numbers", () => {
  it("never reach the markup as NaN or Infinity", () => {
    const bad = [Number.NaN, Number.POSITIVE_INFINITY, Number.NEGATIVE_INFINITY];
    const { container } = render(
      <>
        {bad.map((v, i) => (
          <div key={i}>
            <Meter value={v} label="m" />
            <RingGauge value={v} label="g" size={v}>
              x
            </RingGauge>
            <Sparkline values={[v, 1, v, 1]} label="s" width={v} height={v} min={v} max={v} />
            <StackedBar
              label="b"
              legend
              segments={[
                { id: "a", label: "a", value: v, tone: "ok" },
                { id: "c", label: "c", value: 2, tone: "warn" },
              ]}
            />
            <StateRibbon label="r" from={0} to={v} spans={[{ run: "working", from: v, to: 5 }]} />
            <StateRibbon
              label="r"
              from={0}
              to={10}
              spans={[
                { run: "idle", from: 2, to: v },
                { run: "working", from: v, to: v },
              ]}
            />
            <RunTally counts={counts({ needs: v, working: 2 })} />
          </div>
        ))}
        <Sparkline values={[4, 4]} label="s" />
        <Sparkline values={[1e308, -1e308]} label="s" />
      </>,
    );
    expect(container.innerHTML).not.toMatch(/NaN|Infinity/);
  });
});
