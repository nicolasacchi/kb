// The details of one opened row of "Before you switch off". Read only while the row is open, so a page with many
// terminals asks nothing about the closed ones.

import type { ReactElement } from "react";
import { useQuery } from "@tanstack/react-query";
import { fetchConvTail } from "../../api/convTail";
import { fetchConversation } from "../../api/sessions";
import { fetchTermAgents } from "../../api/termAgents";
import { sessionsUrl } from "../../lib/sessionsUrl";
import { launchHarnessLabel } from "../../lib/termLaunch";
import { relativeAge } from "../../lib/time";
import { clockText } from "../../lib/unsaved";
import { fetchChanges } from "../changesview/changesApi";
import { RestartDetails, type DetailBlock, type DetailDoor } from "../hub/RestartDetails";
import { buildHubUrl } from "../hub/termHub";
import { formatBytes } from "../pause/pauseCopy";
import { CHANGES_PARAM } from "../changesview/changesUrl";
import { consequences, memoryOf, stoodWords, type OffRow } from "./beforeOffModel";
import { lastWords } from "./lastWords";

/** While a row is open its words and helpers are read again this often. */
const AGAIN_MS = 15_000;
const HELPERS_NAMED = 5;

export function BeforeOffDetails({ off, now }: { off: OffRow; now: number }): ReactElement {
  const { row } = off;
  const { term, live, activity } = row;
  const id = term.id;
  const sid = term.session_id ?? null;
  const tail = useQuery({
    queryKey: ["term", "before-off", "tail", id],
    queryFn: ({ signal }) => fetchConvTail(id, null, undefined, signal),
    refetchInterval: AGAIN_MS,
    gcTime: 0,
  });
  const saved = useQuery({
    queryKey: ["term", "before-off", "saved", sid],
    queryFn: ({ signal }) => fetchConversation(sid ?? "", { signal }),
    enabled: sid !== null,
    gcTime: 0,
    retry: false,
  });
  const agents = useQuery({
    queryKey: ["term", "before-off", "agents", id],
    queryFn: ({ signal }) => fetchTermAgents(id, undefined, signal),
    enabled: sid !== null,
    refetchInterval: AGAIN_MS,
    gcTime: 0,
    retry: false,
  });
  const changes = useQuery({
    queryKey: ["term", "before-off", "changes", id],
    queryFn: ({ signal }) => fetchChanges(id, "head", null, signal),
    gcTime: 0,
    retry: false,
  });

  const rows = saved.data?.kind === "ok" ? saved.data.conversation.rows : [];
  const words = lastWords(tail.data?.turns ?? [], rows[rows.length - 1], live?.last_line);
  const request = off.stood === "asks" ? live?.request : undefined;
  const question = request?.question ?? request?.summary;
  const helpers = [...(agents.data?.direct ?? []), ...(agents.data?.runs ?? []).flatMap((r) => r.agents)].filter((a) => a.state === "open");
  const at = words.message?.at ? Date.parse(words.message.at) : Number.NaN;

  const stood = stoodWords(off);

  const blocks: DetailBlock[] = [];
  if (question) {
    const title = request?.kind === "permission" ? "It wants to run" : "The question";
    blocks.push({ key: "question", title: request?.asked_by ? `${title}, from ${request.asked_by}` : title, text: question, items: request?.options });
  }
  if (words.message !== null) {
    blocks.push({ key: "message", title: "Your last message", text: words.message.text, ...(Number.isNaN(at) ? {} : { when: clockText(at / 1000, now) }) });
  }
  if (words.answer !== null) blocks.push({ key: "answer", title: "Its last answer", text: words.answer });
  const doing = words.doing ?? activity.tool;
  if (doing !== null) blocks.push({ key: "doing", title: off.stood === "work" ? "What it is doing" : "What it did last", text: doing });
  if (helpers.length > 0) {
    const more = helpers.length - HELPERS_NAMED;
    blocks.push({
      key: "helpers",
      title: "Helpers at work",
      text: `${helpers.length}`,
      items: [...helpers.slice(0, HELPERS_NAMED).map((h) => h.label), ...(more > 0 ? [`and ${more} more`] : [])],
    });
  }

  const files = changes.data?.state === "listed" ? changes.data.files : null;
  const count = files === null ? 0 : files.length + (changes.data?.more ?? 0);
  const added = (files ?? []).reduce((a, f) => a + (f.added ?? 0), 0);
  const removed = (files ?? []).reduce((a, f) => a + (f.removed ?? 0), 0);
  const held = memoryOf(row);
  const age = term.started_unix > 0 ? relativeAge(term.started_unix, now) : "";
  const written = tail.data?.lastEntryUnix;

  const doors: DetailDoor[] = [];
  if (sid !== null) doors.push({ label: "Session", to: `/sessions/${encodeURIComponent(sid)}` });
  doors.push({ label: "Worklog", to: sessionsUrl({ project: row.project, days: 1 }) });
  doors.push({ label: "Changes", to: `${buildHubUrl({ id })}?${CHANGES_PARAM}=${id}` });

  return (
    <RestartDetails
      lead={{ title: "If you switch off", lines: consequences(off) }}
      blocks={blocks}
      facts={[
        [
          "How it stands",
          stood === null ? null : `${stood}${activity.since === null ? "" : ` since ${clockText(activity.since, now)}`}`,
        ],
        ["Branch", activity.branch ?? term.place?.branch ?? null],
        ["Changed files", files === null ? null : `${count} not committed, ${added} lines added, ${removed} removed`],
        ["Conversation", activity.contextPct === null ? null : `${Math.round(activity.contextPct)} % of its context`],
        ["Last written", written === undefined ? null : clockText(written, now)],
        ["Tool", [launchHarnessLabel(term.harness), age === "" ? "" : age === "now" ? "started just now" : `started ${age} ago`].filter((x) => x !== "").join(", ") || null],
        ["Project", row.project],
        ["Memory", held === null ? null : `about ${formatBytes(held)}`],
      ]}
      doors={doors}
    />
  );
}
