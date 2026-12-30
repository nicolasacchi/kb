// AGENTVIEW - the words for what an agent did, from the counts of the daemon (`kb-agent-about/1`). Pure. The daemon
// says which steps are which; here a kind and its counts become one line, and nothing is added up: the groups count
// different things (files, commits, calls).

import type { TermAgentGroup } from "../../api/generated/TermAgentGroup";
import type { TermAgentStepKind } from "../../api/generated/TermAgentStepKind";
import type { TermAgentValue } from "../../api/generated/TermAgentValue";

const times = (n: number): string => (n === 1 ? "once" : `${n} times`);
const many = (n: number, one: string, more = `${one}s`): string => `${n} ${n === 1 ? one : more}`;

/** Every try of the kind failed, so there is nothing to count. */
const TRIED: Partial<Record<TermAgentStepKind, string>> = {
  changed: "Tried to change a file",
  commit: "Tried to commit",
  read: "Tried to read a file",
  pull: "Tried to open a pull request",
};

/** One line. `all`: the other groups; beside checks, commits or pull requests the rest of the commands are "other" ones. */
export function groupText(g: TermAgentGroup, all: readonly TermAgentGroup[]): string {
  const n = g.count;
  if (n === 0) return TRIED[g.kind] ?? `Tried ${times(g.calls)}`;
  switch (g.kind) {
    case "changed":
      return `Changed ${many(n, "file")}`;
    case "check":
      // Only a check that failed says something by itself; a search that found nothing is no trouble.
      return `Ran ${many(n, "check")}${g.failed > 0 ? `, ${g.failed} failed` : ""}`;
    case "commit":
      return many(n, "commit");
    case "pull":
      return many(n, "pull request");
    case "read":
      return `Read ${many(n, "file")}`;
    case "look":
      return `Looked around ${times(n)}`;
    case "web":
      return `Used the web ${times(n)}`;
    case "agent":
      return `Started ${many(n, "agent")}`;
    case "command": {
      const rest = all.some((x) => x.kind === "check" || x.kind === "commit" || x.kind === "pull");
      return `Ran ${many(n, rest ? "other command" : "command")}`;
    }
    case "other":
      return many(n, "other step");
  }
}

/** The answer is longer than about twelve lines of the narrow panel. */
export const isLong = (text: string): boolean => text.length > 540 || text.split("\n").length > 12;

/** About how many lines a value takes in the narrow panel, where a label stands over what it names. */
function linesOf(v: TermAgentValue): number {
  const text = (t: string): number => t.split("\n").reduce((n, line) => n + Math.max(1, Math.ceil(line.length / 45)), 0);
  const record = (fields: readonly { value: TermAgentValue }[]): number => fields.reduce((n, f) => n + 1 + linesOf(f.value), 0);
  switch (v.kind) {
    case "text":
      return text(v.text);
    case "list":
      return v.items.reduce((n, x) => n + text(x), 0);
    case "records":
      return v.records.reduce((n, r) => n + record(r), 0);
    case "record":
      return record(v.fields);
    default:
      return 1;
  }
}

/** The same for one field of an answer: a list of forty problems is as long as a long text. */
export const isLongValue = (v: TermAgentValue): boolean => (v.kind === "text" ? isLong(v.text) : linesOf(v) > 12);

/** "14:32", in the reader's own time. */
export const clockTime = (unix: number): string => new Date(unix * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
