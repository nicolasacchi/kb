// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter, Route, Routes, useLocation } from "react-router-dom";

const m = vi.hoisted(() => ({ identity: { terminal_admitted: true } as { terminal_admitted: boolean } | null }));
vi.mock("../../hooks/useArtifactHost", () => ({ useIdentity: () => m.identity }));

import { UploadEntry } from "./UploadEntry";
import { clearHandoff, peekHandoff } from "./handoff";

function Where() {
  const l = useLocation();
  return <span data-testid="where">{l.pathname + l.search}</span>;
}
const mount = (props: Parameters<typeof UploadEntry>[0] = {}) =>
  render(
    <MemoryRouter initialEntries={["/"]}>
      <Routes>
        <Route path="*" element={<><UploadEntry {...props} /><Where /></>} />
      </Routes>
    </MemoryRouter>,
  );

afterEach(() => {
  cleanup();
  clearHandoff();
  m.identity = { terminal_admitted: true };
});

describe("UploadEntry", () => {
  it("renders nothing unless the terminal tier is admitted", () => {
    m.identity = { terminal_admitted: false };
    mount();
    expect(screen.queryByTestId("upload-entry")).toBeNull();
    cleanup();
    m.identity = null;
    mount();
    expect(screen.queryByTestId("upload-entry")).toBeNull();
  });
  it("the input takes any type and several files", () => {
    mount();
    const input = screen.getByTestId("upload-entry-input") as HTMLInputElement;
    expect(input.type).toBe("file");
    expect(input.multiple).toBe(true);
    expect(input.hasAttribute("accept")).toBe(false);
  });
  it("picking files hands them off, calls onNavigate first and goes to /send-file", async () => {
    const order: string[] = [];
    mount({ onNavigate: () => order.push(`nav:${peekHandoff().length}`) });
    const input = screen.getByTestId("upload-entry-input") as HTMLInputElement;
    Object.defineProperty(input, "files", { value: [new File(["a"], "a.pdf"), new File(["b"], "b.json")], configurable: true });
    await act(async () => {
      fireEvent.change(input);
    });
    expect(order).toEqual(["nav:2"]);
    expect(peekHandoff().map((f) => f.name)).toEqual(["a.pdf", "b.json"]);
    expect(screen.getByTestId("where").textContent).toBe("/send-file");
  });
  it("carries the preselected terminal and ignores an empty pick", async () => {
    mount({ term: "t1" });
    const input = screen.getByTestId("upload-entry-input") as HTMLInputElement;
    Object.defineProperty(input, "files", { value: [], configurable: true });
    await act(async () => {
      fireEvent.change(input);
    });
    expect(screen.getByTestId("where").textContent).toBe("/");
    Object.defineProperty(input, "files", { value: [new File(["a"], "a")], configurable: true });
    await act(async () => {
      fireEvent.change(input);
    });
    expect(screen.getByTestId("where").textContent).toBe("/send-file?term=t1");
  });
});
