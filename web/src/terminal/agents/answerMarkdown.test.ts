import { expect, it } from "vitest";
import { parseAbout } from "../../api/agentAbout";
import type { TermAgentGave } from "../../api/generated/TermAgentGave";
import { aboutFinished } from "./about.testkit";
import { answerMarkdown } from "./answerMarkdown";

const gave = (over: Partial<TermAgentGave>): TermAgentGave => ({ times: 1, worked_on: false, first: "", cut: false, ...over });

it("a text goes on as it is", () => {
  expect(answerMarkdown(gave({ text: "# Done\n\nAll of it." }))).toBe("# Done\n\nAll of it.");
});

it("fields become labels and values, never JSON", () => {
  expect(answerMarkdown(parseAbout(aboutFinished())!.gave!)).toBe(
    [
      "**Summary:** Two fields differ from the docs.",
      "**Ready:** No",
      "**Open points:**\n\n- rename the field\n- add the limit",
      "**Problems:**\n\n1. **File:** src/route.rs\n   **Line:** 42",
    ].join("\n\n"),
  );
});

it("lines inside a value, records in records, what was left out, and nothing", () => {
  const text = answerMarkdown(
    gave({
      fields: [
        { name: "a", label: "Notes", value: { kind: "text", text: "one\ntwo" } },
        { name: "b", label: "None", value: { kind: "empty" } },
        { name: "c", label: "Mixed", value: { kind: "records", more: 2, records: [[{ name: "", label: "", value: { kind: "text", text: "plain" } }]] } },
        { name: "d", label: "Where", value: { kind: "record", fields: [{ name: "f", label: "File", value: { kind: "text", text: "a.rs" } }] } },
        { name: "e", label: "Some", value: { kind: "list", items: ["x\ny"], more: 3 } },
      ],
    }),
  );
  expect(text).toBe(
    ["**Notes:**\none\ntwo", "**None:** Nothing", "**Mixed:**\n\n1. plain\n\n(2 more)", "**Where:**\n\n- **File:** a.rs", "**Some:**\n\n- x\n  y\n- (3 more)"].join("\n\n"),
  );
});
