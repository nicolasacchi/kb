// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import NowBand from "./NowBand";
import { glyphForKind } from "../../lib/slateGlyphs";

afterEach(cleanup);

function band(mobile: boolean) {
  const onPickTopic = vi.fn();
  render(
    <NowBand
      rows={[]}
      warns={[]}
      topics={["alpha", "beta"]}
      activeTopic={null}
      onPickTopic={onPickTopic}
      onCompose={() => {}}
      onOpenHistory={() => {}}
      onToggleSwimlanes={mobile ? undefined : () => {}}
      mobile={mobile}
    />,
  );
  return { onPickTopic };
}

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
    expect(document.querySelector(".slate-now__title")!.textContent).toContain(glyphForKind("now").glyph);
  });
});
