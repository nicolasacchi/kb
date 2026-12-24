// @vitest-environment jsdom
//
// TERMUI - what the full-screen reader's bar says about the terminal's state: the word of the title bar it covers.
import { cleanup, render } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";

vi.mock("../useTermTitle", () => ({ useTermTitle: () => ({ title: "Fix the login form", source: "derived", run: "working" }) }));

import { TermHeader } from "../TermHeader";
import { ReaderHead } from "./ReaderHead";

afterEach(cleanup);

it("says the title bar's own word for every phase of the stream", () => {
  const words: string[] = [];
  for (const phase of ["connecting", "reconnecting", "expired", "blocked", "ended"]) {
    const flags = { harness: "claude", phase, needsYou: true, working: true };
    const reader = render(<ReaderHead termId="t1" {...flags} />);
    const bar = render(<TermHeader compact={false} chips={[]} {...flags} />);
    const said = reader.container.querySelector(".kb-runbadge__word")!.textContent!;
    expect(said, phase).toBe(bar.container.querySelector(".kb-term__state-word")!.textContent);
    words.push(said);
    reader.unmount();
    bar.unmount();
  }
  expect(words).toEqual(["connecting", "reconnecting", "signed out", "blocked", "ended"]);
});
