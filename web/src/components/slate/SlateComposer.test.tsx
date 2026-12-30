// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import SlateComposer from "./SlateComposer";

vi.mock("../LazyMarkdownEditor", () => ({ default: () => null }));

async function submitAsk(pick?: string) {
  const onSubmit = vi.fn().mockResolvedValue(undefined);
  render(
    <SlateComposer open seed={{ kind: "ask" }} topics={[]} onClose={() => {}} onSubmit={onSubmit} />,
  );
  if (pick) fireEvent.change(screen.getByLabelText("To"), { target: { value: pick } });
  fireEvent.change(screen.getByLabelText("Line"), { target: { value: "which db?" } });
  fireEvent.click(screen.getByRole("button", { name: "Post" }));
  await waitFor(() => expect(onSubmit).toHaveBeenCalled());
  return onSubmit.mock.calls[0][0];
}

afterEach(() => {
  cleanup();
  localStorage.clear();
});

describe("SlateComposer on a closed board", () => {
  it("says board", () => {
    render(<SlateComposer slug="demo" open closed topics={[]} onClose={vi.fn()} onSubmit={vi.fn()} />);
    expect(screen.getByRole("alert").textContent).toBe("This board is closed. Reopen it before posting.");
  });
});

describe("SlateComposer keeps text that was not posted", () => {
  const form = (seed: object | undefined, onSubmit = vi.fn().mockResolvedValue(undefined), onClose = vi.fn()) => {
    const r = render(
      <SlateComposer slug="demo" open seed={seed} topics={[]} onClose={onClose} onSubmit={onSubmit} />,
    );
    return { ...r, onSubmit, onClose };
  };
  const line = () => screen.getByLabelText("Line") as HTMLInputElement;

  it("a reload brings back the text and the kind, and says so", () => {
    const first = form(undefined);
    expect(screen.queryByTestId("slate-composer-kept")).toBeNull();
    fireEvent.change(screen.getByLabelText("Kind"), { target: { value: "idea" } });
    fireEvent.change(line(), { target: { value: "half a thought" } });
    first.unmount();
    form(undefined);
    expect(line().value).toBe("half a thought");
    expect((screen.getByLabelText("Kind") as HTMLSelectElement).value).toBe("idea");
    expect(screen.getByTestId("slate-composer-kept")).toBeTruthy();
  });

  it("an answer to one ask never shows up in another, nor in a new post", () => {
    const first = form({ kind: "answer", re: 5, reLine: "which db?" });
    fireEvent.change(line(), { target: { value: "sqlite" } });
    first.unmount();
    const other = form({ kind: "answer", re: 6, reLine: "and the port?" });
    expect(line().value).toBe("");
    other.unmount();
    form(undefined);
    expect(line().value).toBe("");
  });

  it("Start over goes back to the seed and forgets the text", () => {
    const seed = { kind: "found" as const, line: "as posted", refs: ["path:a.rs"], supersedes: 4 };
    const first = form(seed);
    fireEvent.change(line(), { target: { value: "rewritten" } });
    first.unmount();
    const again = form(seed);
    expect(line().value).toBe("rewritten");
    fireEvent.click(screen.getByRole("button", { name: "Start over" }));
    expect(line().value).toBe("as posted");
    again.unmount();
    form(seed);
    expect(line().value).toBe("as posted");
  });

  it("a refused post leaves the form open with its text; a taken one clears it", async () => {
    const refused = form({ kind: "idea" }, vi.fn().mockResolvedValue(null));
    fireEvent.change(line(), { target: { value: "try x" } });
    fireEvent.click(screen.getByRole("button", { name: "Post" }));
    await waitFor(() => expect(refused.onSubmit).toHaveBeenCalled());
    await waitFor(() =>
      expect((screen.getByRole("button", { name: "Post" }) as HTMLButtonElement).disabled).toBe(false),
    );
    expect(refused.onClose).not.toHaveBeenCalled();
    expect(line().value).toBe("try x");
    refused.unmount();

    const taken = form({ kind: "idea" });
    fireEvent.click(screen.getByRole("button", { name: "Post" }));
    await waitFor(() => expect(taken.onClose).toHaveBeenCalled());
    taken.unmount();
    form({ kind: "idea" });
    expect(line().value).toBe("");
  });
});

describe("SlateComposer to select", () => {
  it("defaults to any and sends no to", async () => {
    const body = await submitAsk();
    expect("to" in body).toBe(false);
  });

  it("sends to: you", async () => {
    const body = await submitAsk("you");
    expect(body.to).toBe("you");
  });

  it("sends a harness", async () => {
    const body = await submitAsk("omp");
    expect(body.to).toBe("omp");
  });

  it("offers every addressee", () => {
    render(<SlateComposer open seed={{ kind: "ask" }} topics={[]} onClose={() => {}} onSubmit={vi.fn()} />);
    const opts = Array.from(screen.getByLabelText("To").querySelectorAll("option")).map((o) => o.value);
    expect(opts).toEqual(["any", "you", "claude", "codex", "opencode", "grok", "omp"]);
  });

  it("is absent for other kinds", () => {
    render(<SlateComposer open seed={{ kind: "idea" }} topics={[]} onClose={() => {}} onSubmit={vi.fn()} />);
    expect(screen.queryByLabelText("To")).toBeNull();
  });
});

function mountC(seed: object, mobile = false) {
  const onSubmit = vi.fn().mockResolvedValue(undefined);
  const r = render(
    <SlateComposer open seed={seed} topics={[]} mobile={mobile} onClose={() => {}} onSubmit={onSubmit} />,
  );
  return { onSubmit, r };
}

async function post(onSubmit: ReturnType<typeof vi.fn>) {
  fireEvent.click(screen.getByRole("button", { name: /^(Post|Rewrite)$/ }));
  await waitFor(() => expect(onSubmit).toHaveBeenCalled());
  return onSubmit.mock.calls[onSubmit.mock.calls.length - 1][0];
}

describe("SlateComposer to edge cases", () => {
  it("switching ask+you to idea posts no to", async () => {
    const { onSubmit } = mountC({ kind: "ask" });
    fireEvent.change(screen.getByLabelText("To"), { target: { value: "you" } });
    fireEvent.change(screen.getByLabelText("Kind"), { target: { value: "idea" } });
    fireEvent.change(screen.getByLabelText("Line"), { target: { value: "try x" } });
    const body = await post(onSubmit);
    expect(body.kind).toBe("idea");
    expect("to" in body).toBe(false);
  });

  it("edit seed preselects you; any omits to; reopening with another seed resets", async () => {
    const onSubmit = vi.fn().mockResolvedValue(undefined);
    const ui = (seed: object) => (
      <SlateComposer open seed={seed} topics={[]} onClose={() => {}} onSubmit={onSubmit} />
    );
    const { rerender } = render(ui({ kind: "ask", line: "q?", to: "you", supersedes: 3 }));
    expect((screen.getByLabelText("To") as HTMLSelectElement).value).toBe("you");
    fireEvent.change(screen.getByLabelText("To"), { target: { value: "any" } });
    expect("to" in (await post(onSubmit))).toBe(false);
    rerender(ui({ kind: "ask", line: "q2?", to: "omp", supersedes: 4 }));
    expect((screen.getByLabelText("To") as HTMLSelectElement).value).toBe("omp");
  });

  it("mobile addresses an ask too (D35)", async () => {
    const { onSubmit } = mountC({ kind: "ask" }, true);
    fireEvent.change(screen.getByLabelText("To"), { target: { value: "omp" } });
    fireEvent.change(screen.getByLabelText("Line"), { target: { value: "q?" } });
    const body = await post(onSubmit);
    expect(body.to).toBe("omp");
    expect("body" in body).toBe(false);
  });

  it("an answer seed echoes the ask in the mobile sheet and posts re, no to", async () => {
    const { onSubmit } = mountC({ kind: "answer", re: 57, reLine: "which db?" }, true);
    expect(screen.getByRole("heading", { name: "Answer #57" })).toBeTruthy();
    expect(screen.getByTestId("slate-composer-re").textContent).toContain("which db?");
    expect(screen.queryByLabelText("To")).toBeNull();
    fireEvent.change(screen.getByLabelText("Line"), { target: { value: "pg" } });
    const body = await post(onSubmit);
    expect(body.kind).toBe("answer");
    expect(body.re).toBe(57);
    expect("to" in body).toBe(false);
  });

  it("mobile with no seed defaults to idea and can post", async () => {
    const { onSubmit } = mountC({}, true);
    expect(screen.getByRole("radio", { name: "idea" }).getAttribute("aria-checked")).toBe("true");
    fireEvent.change(screen.getByLabelText("Line"), { target: { value: "try x" } });
    const body = await post(onSubmit);
    expect(body.kind).toBe("idea");
  });

  it("switching an answer seed to ask drops re and the answer title", async () => {
    const { onSubmit } = mountC({ kind: "answer", re: 57, reLine: "which db?" }, true);
    fireEvent.click(screen.getByRole("radio", { name: "ask" }));
    expect(screen.queryByTestId("slate-composer-re")).toBeNull();
    expect(screen.getByRole("heading", { name: "Post" })).toBeTruthy();
    fireEvent.change(screen.getByLabelText("To"), { target: { value: "omp" } });
    fireEvent.change(screen.getByLabelText("Line"), { target: { value: "and then?" } });
    const body = await post(onSubmit);
    expect(body.kind).toBe("ask");
    expect(body.to).toBe("omp");
    expect("re" in body).toBe(false);
  });

  it("the answer form is named by its title and described by the ask", () => {
    mountC({ kind: "answer", re: 57, reLine: "which db?" }, true);
    const form = document.getElementById("slate-composer")!;
    expect(form.getAttribute("aria-describedby")).toBe(
      screen.getByTestId("slate-composer-re").id,
    );
    expect(screen.getByRole("heading", { name: "Answer #57" })).toBeTruthy();
  });

  it("phone renders inside a slim Sheet with a 44 px close and a Send primary", () => {
    mountC({ kind: "idea" }, true);
    const sheet = document.querySelector("[data-kb-sheet]")!;
    expect(sheet.classList.contains("kb-sheet--slim")).toBe(true);
    expect(sheet.querySelector("#slate-composer")).not.toBeNull();
    expect(screen.getByRole("button", { name: "Close composer" })).toBeTruthy();
    expect(document.querySelector(".kb-pinsp-scrim")).toBeNull();
    const go = document.querySelector(".slate-composer__go")!;
    expect(go.querySelector("svg")).not.toBeNull();
  });

  it("desktop keeps the drawer with no Sheet and a Kind select", () => {
    mountC({ kind: "idea" }, false);
    expect(document.querySelector("[data-kb-sheet]")).toBeNull();
    expect(document.querySelector("select.slate-composer__kind")).not.toBeNull();
    expect(document.querySelector(".slate-composer__kinds")).toBeNull();
  });

  it("the phone kind chip row selects take and enables the subject rule", async () => {
    const { onSubmit } = mountC({}, true);
    fireEvent.click(screen.getByRole("radio", { name: "take" }));
    expect(screen.getByRole("radio", { name: "take" }).getAttribute("aria-checked")).toBe("true");
    fireEvent.change(screen.getByLabelText("Line"), { target: { value: "taking x" } });
    // A take needs a subject and the phone has no subject field: Post stays disabled.
    expect((screen.getByRole("button", { name: "Post" }) as HTMLButtonElement).disabled).toBe(true);
    expect(onSubmit).not.toHaveBeenCalled();
  });

  it("editing a hand keeps its to", async () => {
    const { onSubmit } = mountC({ kind: "hand", line: "pass it", subject: "s", to: "omp", supersedes: 5 });
    expect(screen.queryByLabelText("To")).toBeNull();
    expect((await post(onSubmit)).to).toBe("omp");
  });

  it("an unknown seeded to appears as an option", () => {
    mountC({ kind: "ask", line: "q?", to: "newharness", supersedes: 5 });
    const sel = screen.getByLabelText("To") as HTMLSelectElement;
    expect(sel.value).toBe("newharness");
    expect(Array.from(sel.options).map((o) => o.value)).toContain("newharness");
  });
});
