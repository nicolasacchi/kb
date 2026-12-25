// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import NowBand from "./NowBand";
import type { SlateBoardCard } from "../../api/slateTypes";

afterEach(cleanup);

function post(seq: number, extra: Partial<SlateBoardCard> = {}): SlateBoardCard {
  return {
    seq,
    id: `p${seq}`,
    kind: "now",
    line: `line ${seq}`,
    who: { origin: "agent", harness: "omp", session_short: "ab12", tag: "omp/ab12" },
    age_secs: 120,
    tier: "whole",
    marks: 0,
    pinned: false,
    contested: false,
    body: null,
    marks_by: [],
    has_sketch: false,
    ...extra,
  };
}

function band(
  mobile: boolean,
  over: Partial<React.ComponentProps<typeof NowBand>> = {},
) {
  const onPickTopic = vi.fn();
  render(
    <MemoryRouter>
      <NowBand
        slug="demo-api"
        rows={[]}
        warns={[]}
        topics={["alpha", "beta"]}
        activeTopic={null}
        onPickTopic={onPickTopic}
        onCompose={() => {}}
        onOpenHistory={() => {}}
        onToggleSwimlanes={mobile ? undefined : () => {}}
        mobile={mobile}
        {...over}
      />
    </MemoryRouter>,
  );
  return { onPickTopic };
}

describe("NowBand, the head of the page", () => {
  it("names the slate as the one h1 and links back to all of them", () => {
    for (const mobile of [true, false]) {
      band(mobile);
      expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("demo-api");
      expect(screen.getByRole("link", { name: "All slates" }).getAttribute("href")).toBe("/slates");
      cleanup();
    }
  });

  it("does not say there is no NOW line before the board was read", () => {
    band(false, { ready: false });
    expect(screen.queryByText(/No NOW line yet/)).toBeNull();
    cleanup();
    band(false);
    expect(screen.getByText(/No NOW line yet/)).toBeTruthy();
  });

  it("draws every row, and stops being sticky when they are many", () => {
    const rows = (n: number) =>
      Array.from({ length: n }, (_, i) => ({ topic: null, label: "—", card: post(i + 1) }));
    band(false, { rows: rows(3), warns: [post(9, { kind: "warn", line: "careful" })] });
    const status = () => screen.getByRole("status", { name: "Now and warnings" });
    expect(status().querySelectorAll("li")).toHaveLength(4);
    expect(status().classList.contains("slate-now--tall")).toBe(false);
    cleanup();
    band(false, { rows: rows(4), warns: [post(9, { kind: "warn", line: "careful" })] });
    expect(status().querySelectorAll("li")).toHaveLength(5);
    expect(status().classList.contains("slate-now--tall")).toBe(true);
  });

  it("shows the j/k cursor on its rows, which can take the keyboard", () => {
    band(false, { rows: [{ topic: "v7", label: "v7", card: post(3) }], focusedSeq: 3 });
    const li = document.getElementById("slate-post-3")!;
    expect(li.classList.contains("is-focused")).toBe(true);
    expect(li.getAttribute("tabindex")).toBe("-1");
    expect(li.textContent).toContain("v7");
  });
});

describe("NowBand phone (PH2-SESB)", () => {
  it("is one row of filter, history and post icon controls", () => {
    band(true);
    const bar = document.querySelector(".slate-now__bar")!;
    const btns = Array.from(bar.querySelectorAll("button"));
    expect(btns.map((b) => b.getAttribute("data-act"))).toEqual(["topics", "history", "compose"]);
    for (const b of btns) {
      expect(b.querySelector("svg")).not.toBeNull();
      expect(b.getAttribute("aria-label")).toBeTruthy();
      expect(b.textContent).toBe("");
    }
    expect(document.querySelector('[data-act="swimlanes"]')).toBeNull();
    expect(screen.getByRole("status", { name: "Now and warnings" })).toBeTruthy();
  });

  it("keeps the topic chips inside the sheet, with aria-pressed", () => {
    const { onPickTopic } = band(true);
    expect(document.querySelector(".slate-now__topics")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Filter by topic" }));
    const sheet = document.querySelector("[data-kb-sheet]")!;
    expect(sheet.classList.contains("kb-sheet--slim")).toBe(true);
    const chips = sheet.querySelectorAll(".slate-topic");
    expect(chips.length).toBe(3);
    expect(chips[0].getAttribute("aria-pressed")).toBe("true");
    fireEvent.click(chips[2]);
    expect(onPickTopic).toHaveBeenCalledWith("beta");
    expect(document.querySelector("[data-kb-sheet]")).toBeNull();
  });

  it("desktop (DK-SESS-B): swimlanes and history are icon toggles, Post the one accent button", () => {
    band(false);
    expect(document.querySelector(".slate-now__bar .slate-now__topics")).not.toBeNull();
    const sw = screen.getByRole("button", { name: "swimlanes" });
    expect(sw.getAttribute("data-act")).toBe("swimlanes");
    expect(sw.getAttribute("aria-pressed")).toBe("false");
    expect(sw.textContent).toBe("");
    expect(sw.querySelector("svg")).not.toBeNull();
    const hist = screen.getByRole("button", { name: "history" });
    expect(hist.getAttribute("data-act")).toBe("history");
    expect(hist.textContent).toBe("");
    const primary = document.querySelectorAll(".slate-now__act--primary");
    expect(primary.length).toBe(1);
    expect(primary[0].getAttribute("data-act")).toBe("compose");
    expect(primary[0].textContent).toContain("post");
    expect(screen.getByRole("status", { name: "Now and warnings" })).toBeTruthy();
    expect(screen.getByRole("group", { name: "Filter by topic" })).toBeTruthy();
    expect(document.querySelector("[data-kb-sheet]")).toBeNull();
  });
});
