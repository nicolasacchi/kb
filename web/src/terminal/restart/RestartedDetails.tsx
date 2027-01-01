// The opened row of one terminal that a restart closed. Read only when he opens it, so a machine that has just come
// up is not asked for git and helpers of every terminal at once.

import type { ReactElement } from "react";
import { useQuery } from "@tanstack/react-query";
import { useSessionCard } from "../../hooks/useSessionCard";
import { groupedNumber } from "../../lib/numberText";
import { sessionsUrl } from "../../lib/sessionsUrl";
import { launchHarnessLabel } from "../../lib/termLaunch";
import { dayBucket } from "../../lib/time";
import { CHANGES_PARAM } from "../changesview/changesUrl";
import { RestartDetails, type DetailBlock, type DetailDoor } from "../hub/RestartDetails";
import { buildHubUrl } from "../hub/termHub";
import { formatWhen } from "../pause/pauseCopy";
import { fetchRestartDetails } from "./restartApi";
import { WAS_WORDS, type BoxRow } from "./restartModel";

const count = (n: number, one: string, many: string): string => `${n} ${n === 1 ? one : many}`;

export function RestartedDetails({ box, now, stoppedUnix }: { box: BoxRow; now: number; stoppedUnix: number }): ReactElement {
  const { row, at } = box;
  const { term } = row;
  const read = useQuery({
    queryKey: ["term", "restart", "row", at.id],
    queryFn: ({ signal }) => fetchRestartDetails(at.id, signal),
    staleTime: 60_000,
    gcTime: 60_000,
    retry: false,
  });
  const d = read.data ?? null;
  const sid = d?.session_id ?? term.session_id ?? term.ended?.resume.resume_sid ?? null;
  const { card } = useSessionCard(sid ?? "", { enabled: sid !== null });
  if (read.isPending) return <p>Reading how it stood.</p>;

  const blocks: DetailBlock[] = [];
  if (at.was === "asked") {
    for (const [i, q] of (d?.questions ?? []).entries()) blocks.push({ key: `question-${i}`, title: "The question", text: q.text, items: q.choices });
    if ((d?.questions.length ?? 0) === 0 && d?.tool) blocks.push({ key: "wanted", title: "It wanted to run", text: `${d.tool.tool}: ${d.tool.text}` });
  }
  if (d?.prompt !== undefined) {
    blocks.push({ key: "message", title: "Your last message", text: d.prompt, ...(d.prompt_unix === undefined ? {} : { when: formatWhen(d.prompt_unix, now) }) });
  }
  if (d?.answer !== undefined) blocks.push({ key: "answer", title: "Its last answer", text: d.answer });
  if (at.was === "working" && d?.tool) blocks.push({ key: "doing", title: "What it was doing", text: d.tool.text === "" ? d.tool.tool : `${d.tool.tool}: ${d.tool.text}` });
  if (d !== null && d.helpers.length > 0) blocks.push({ key: "helpers", title: "Helpers at work", text: "", items: d.helpers });
  const lost = [
    d?.command,
    d !== null && d.files > 0 ? count(d.files, "file you had sent", "files you had sent") : undefined,
    d !== null && d.helpers.length > 0 ? "The work the helpers had not finished" : undefined,
  ].filter((x) => x !== undefined);
  if (lost.length > 0) blocks.push({ key: "lost", title: "Does not come back by itself", text: "", items: lost });

  const tokens = card?.stats?.stats?.context_tokens ?? null;
  const saved = d?.saved_unix === undefined ? "" : formatWhen(d.saved_unix, now);
  const size = [tokens === null ? "" : `${groupedNumber(tokens)} tokens`, saved === "" ? "" : `saved to ${saved}`].filter((x) => x !== "").join(", ");
  const branch = [
    d?.branch ?? "",
    d?.changed === undefined ? "" : d.changed === 0 ? "no changed files" : count(d.changed, "changed file", "changed files"),
  ].filter((x) => x !== "");
  const started = d?.started_unix ?? (term.started_unix > 0 ? term.started_unix : undefined);
  const tool = [term.harness === "" ? "" : launchHarnessLabel(term.harness), started === undefined ? "" : `started ${formatWhen(started, now)}`].filter((x) => x !== "");
  const since = at.since_unix === undefined ? "" : formatWhen(at.since_unix, now);

  const doors: DetailDoor[] = [];
  if (sid !== null) doors.push({ label: "Session", to: `/sessions/${encodeURIComponent(sid)}` });
  doors.push({ label: "Worklog", to: sessionsUrl({ project: row.project, days: 1, ...(stoppedUnix > 0 ? { d: dayBucket(stoppedUnix) } : {}) }) });
  doors.push({ label: "Changes", to: `${buildHubUrl({ id: at.id })}?${CHANGES_PARAM}=${at.id}`, ...(at.step === "open" ? {} : { off: "after Reopen" }) });

  return (
    <>
      {read.isError ? <p role="alert">Its last words cannot be read now.</p> : null}
      <RestartDetails
        blocks={blocks}
        facts={[
          [at.was === undefined ? "" : WAS_WORDS[at.was], at.was === undefined || since === "" ? null : at.was === "finished" ? since : `since ${since}`],
          ["Branch", branch.length === 0 ? null : branch.join(", ")],
          ["Conversation", size === "" ? null : size],
          ["Tool", tool.length === 0 ? null : tool.join(", ")],
          ["Project", row.project],
        ]}
        doors={doors}
      />
    </>
  );
}
