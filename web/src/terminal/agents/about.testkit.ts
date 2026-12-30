// AGENTVIEW - the examples of the wire of one agent (docs/http-api.md): what the page's tests read is what the route
// sends. Written by hand; every name and text in them is invented.

export type Wire = Record<string, unknown>;

const copy = (v: Wire): Wire => JSON.parse(JSON.stringify(v)) as Wire;

const FINISHED: Wire = {
  schema: "kb-agent-about/1",
  available: true,
  as_of_unix: 1800000000,
  rev: "71-48213-9120",
  partial: false,
  asked: {
    first: "Check the wire of the new route against the docs. Report every field that differs.",
    text: "Check the wire of the new route against the docs. Report every field that differs.\n\n## Files\n- docs/api.md\n- src/route.rs",
    cut: false,
    chars: 121,
    operator: { text: "make the agents easier to understand", cut: false },
    later: [],
    later_more: 0,
    after: [{ id: "a0000000000000011", label: "study-wire" }],
  },
  did: {
    steps: 73,
    groups: [
      { kind: "changed", count: 3, calls: 7, failed: 0 },
      { kind: "check", count: 5, calls: 5, failed: 1 },
      { kind: "commit", count: 2, calls: 2, failed: 0 },
      { kind: "read", count: 12, calls: 15, failed: 0 },
      { kind: "look", count: 31, calls: 31, failed: 2 },
      { kind: "command", count: 13, calls: 13, failed: 1 },
    ],
  },
  gave: {
    at_unix: 1799999900,
    times: 1,
    worked_on: false,
    first: "Two fields differ from the docs.",
    fields: [
      { name: "summary", label: "Summary", value: { kind: "text", text: "Two fields differ from the docs." } },
      { name: "ready", label: "Ready", value: { kind: "flag", on: false } },
      { name: "open_points", label: "Open points", value: { kind: "list", items: ["rename the field", "add the limit"], more: 0 } },
      {
        name: "problems",
        label: "Problems",
        value: {
          kind: "records",
          records: [
            [
              { name: "file", label: "File", value: { kind: "text", text: "src/route.rs" } },
              { name: "line", label: "Line", value: { kind: "number", text: "42" } },
            ],
          ],
          more: 0,
        },
      },
    ],
    cut: false,
  },
};

const AT_WORK: Wire = {
  schema: "kb-agent-about/1",
  available: true,
  as_of_unix: 1800000000,
  rev: "90-20110-0",
  partial: false,
  asked: {
    first: "Find where the routes are declared.",
    text: "Find where the routes are declared.",
    cut: false,
    chars: 35,
    context: { text: "The project is a small web server.", cut: false },
    later: [
      { at_unix: 1799999800, text: "Look at the tests too.", cut: false },
      { at_unix: 1799999850, from: "Docs", text: "The routes are listed in the docs as well.", cut: false },
    ],
    later_more: 0,
    after: [],
  },
  did: {
    steps: 4,
    groups: [
      { kind: "read", count: 2, calls: 2, failed: 0 },
      { kind: "look", count: 2, calls: 2, failed: 0 },
    ],
  },
  words: { at_unix: 1799999950, text: "The routes are in one file. Now the tests." },
};

const LIMIT: Wire = {
  schema: "kb-agent-about/1",
  available: true,
  as_of_unix: 1800000000,
  rev: "77-9000-0",
  partial: false,
  asked: { first: "Review the change.", text: "Review the change.", cut: false, chars: 18, later: [], later_more: 0, after: [] },
  did: { steps: 1, groups: [{ kind: "look", count: 1, calls: 1, failed: 0 }] },
  trouble: { why: "limit", at_unix: 1799999700, text: "You have hit your weekly limit." },
};

const CHECKS: Wire = {
  schema: "kb-agent-steps/1",
  available: true,
  as_of_unix: 1800000000,
  partial: false,
  kind: "check",
  total: 2,
  more: 0,
  steps: [
    { n: 41, at_unix: 1799999500, tool: "Bash", target: "cargo test -p demo", result: "failed", note: "Exit code 101" },
    { n: 52, at_unix: 1799999600, tool: "Bash", target: "cargo test -p demo", result: "ok" },
  ],
};

const WHOLE: Wire = {
  schema: "kb-agent-asked/1",
  available: true,
  as_of_unix: 1800000000,
  text: "Check the wire of the new route against the docs. Report every field that differs.\n\nThe whole of it, to the last line.",
  cut: false,
};

/** A: an agent of a workflow that finished with fields. */
export const aboutFinished = (over: Wire = {}): Wire => ({ ...copy(FINISHED), ...over });
/** B: an omp agent at work. */
export const aboutAtWork = (over: Wire = {}): Wire => ({ ...copy(AT_WORK), ...over });
/** C: stopped on a usage limit. */
export const aboutLimit = (over: Wire = {}): Wire => ({ ...copy(LIMIT), ...over });
/** D: nothing new since `rev`. */
export const aboutUnchanged = (rev: string): Wire => ({ schema: "kb-agent-about/1", available: true, as_of_unix: 1800000003, rev, unchanged: true, partial: false });
/** E: the checks of A. */
export const stepsOfChecks = (over: Wire = {}): Wire => ({ ...copy(CHECKS), ...over });
/** F: the whole request of A. */
export const askedWhole = (over: Wire = {}): Wire => ({ ...copy(WHOLE), ...over });
