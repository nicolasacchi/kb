// One named group of terminals in the Worklog, `/sessions?group=<id>`: its name, "Open again" when it is closed, and
// all its saved sessions, newest first, whatever their day. The daemon picks them (`GET /api/sessions?group=`); it
// orders them as it orders every list. `GroupPicker` is the one control that leads here.

import { useMemo, useState, type ReactElement } from "react";
import { Link, useNavigate } from "react-router-dom";
import { useInfiniteQuery, useQueryClient } from "@tanstack/react-query";
import { Icon } from "@kb/ui/icons";
import { LoadingRows } from "@kb/ui/LoadingRows";
import { Menu, type MenuItem } from "@kb/ui/Menu";
import { MoreSheet, type MoreRow } from "@kb/ui/MoreSheet";
import { StateCard } from "@kb/ui/StateCard";
import type { NamedGroup } from "../../api/generated/NamedGroup";
import { ApiError } from "../../api/client";
import { fetchSessionsPage, type SessionRow } from "../../api/sessions";
import { useRowRoving } from "../../hooks/useRowRoving";
import { plainMarkdown } from "../../lib/plainMarkdown";
import { wayFact } from "../../lib/sessionWays";
import { sessionTurnUrl } from "../../lib/sessionsUrl";
import { launchHarnessLabel } from "../../lib/termLaunch";
import { timeAgo } from "../../lib/time";
import { toast } from "../../lib/toast";
import { FullscreenPortal } from "../../terminal/FullscreenPortal";
import { changeGroup, groupRefusal } from "../../terminal/groups/groupMoves";
import { GROUPS_KEY, GROUP_SESSIONS_KEY } from "../../terminal/groups/groupsApi";
import type { Groups } from "../../terminal/groups/useGroups";
import { ContinueInTerminal } from "../ContinueInTerminal";
import { RowMenu } from "./RowMenu";
import { rowIds, WorklogRows } from "./WorklogFamily";
import { GROUP_ROW } from "./WorklogGroup";

/** As many at a time as a reader can take in; the rest is one press away. */
const PAGE = 20;

export interface GroupPickerProps {
  open: readonly NamedGroup[];
  closed: readonly NamedGroup[];
  current: string | null;
  onPick: (id: string | null) => void;
  phone: boolean;
}

/** On a phone its choices are a sheet: the strip it stands in scrolls and fades, so a menu inside it is cut off. */
export function GroupPicker({ open, closed, current, onPick, phone }: GroupPickerProps): ReactElement {
  const [sheet, setSheet] = useState(false);
  const name = [...open, ...closed].find((g) => g.id === current)?.name;
  const face = (
    <>
      Group: <bdi>{current === null ? "all" : (name ?? "unknown")}</bdi>
    </>
  );
  const chip = `kb-hub__chip${current === null ? "" : " is-on"}`;
  if (phone) {
    const row = (g: NamedGroup): MoreRow => ({
      label: g.name,
      testId: "worklog-group-choice",
      attrs: { "data-group": g.id },
      pressed: g.id === current,
      onSelect: () => onPick(g.id),
    });
    const rows: MoreRow[] = [
      { label: "All", testId: "worklog-group-all", pressed: current === null, onSelect: () => onPick(null) },
      ...open.map(row),
      ...(closed.length === 0 ? [] : [{ kind: "heading" as const, label: "Closed" }, ...closed.map(row)]),
    ];
    return (
      <>
        <button type="button" className={chip} data-testid="worklog-group-pick" aria-haspopup="dialog" aria-expanded={sheet} onClick={() => setSheet(true)}>
          {face}
        </button>
        <FullscreenPortal>
          <MoreSheet open={sheet} onClose={() => setSheet(false)} title="Groups" rows={rows} />
        </FullscreenPortal>
      </>
    );
  }
  const entry = (g: NamedGroup): MenuItem => ({
    id: g.id,
    label: g.name,
    attrs: { "data-testid": "worklog-group-choice", "data-group": g.id },
    onSelect: () => onPick(g.id),
  });
  const items: MenuItem[] = [
    { id: "all", label: "All", attrs: { "data-testid": "worklog-group-all" }, onSelect: () => onPick(null) },
    ...open.map(entry),
    ...(closed.length === 0 ? [] : [{ heading: "Closed" }, ...closed.map(entry)]),
  ];
  return (
    <Menu
      items={items}
      surfaceLabel="Groups"
      className="kb-wlog__groupmenu"
      trigger={(ctx) => (
        <button ref={ctx.ref} id={ctx.triggerId} type="button" className={chip} data-testid="worklog-group-pick" {...ctx.aria} onClick={ctx.toggle}>
          {face}
        </button>
      )}
    />
  );
}

const startedWords = (s: SessionRow): string => {
  const started = timeAgo(s.started_at);
  return started === "" ? "" : `started ${started}`;
};

function Row({ s, stop, from, family }: { s: SessionRow; stop: boolean; from: string; family: boolean }): ReactElement {
  const tab = stop ? 0 : -1;
  const line = plainMarkdown(s.outcome ?? "");
  // The list is in the order they started in, so that is the time a row says.
  const started = startedWords(s);
  return (
    <li className="kb-wlog__item" data-testid="worklog-item" data-session-id={s.session_id}>
      <Link className="kb-wlog__row" to={sessionTurnUrl(s.session_id, null)} state={{ from }} tabIndex={tab} data-testid="worklog-row">
        <span className="kb-wlog__name" dir="auto">
          {s.display_name}
        </span>
        {line === "" ? null : (
          <span className="kb-wlog__last" dir="auto">
            {line}
          </span>
        )}
        <span className="kb-wlog__facts">{[s.folder ?? "", launchHarnessLabel(s.harness), started, wayFact(s, family) ?? ""].filter((f) => f !== "").join(" · ")}</span>
      </Link>
      <ContinueInTerminal session={{ session_id: s.session_id, segment_of: s.segment_of }} className="kb-wlog__go" tabIndex={tab} />
      <RowMenu sid={s.session_id} title={s.display_name} tabIndex={tab} />
    </li>
  );
}

export interface NamedGroupViewProps {
  id: string;
  groups: Groups;
  /** Only this project's sessions of the group, when the address says so. */
  project: string | null;
  /** This group with every project of it. */
  whole: string;
  /** The Worklog without a group. */
  back: string;
  /** The address of this page, for the way back from a session. */
  from: string;
  /** A caller of the terminal tier: only there can a closed group be opened. */
  admitted: boolean;
}

export function NamedGroupView({ id, groups, project, whole, back, from, admitted }: NamedGroupViewProps): ReactElement {
  const qc = useQueryClient();
  const navigate = useNavigate();
  const closed = groups.closed.find((g) => g.id === id);
  const group = closed ?? groups.open.find((g) => g.id === id);
  const list = useInfiniteQuery({
    // Not under `GROUPS_KEY`: an agent that joins the group must not push the rows down while they are read.
    queryKey: [...GROUP_SESSIONS_KEY, id, project] as const,
    queryFn: ({ pageParam, signal }) =>
      fetchSessionsPage({ group: id, project: project ?? undefined, limit: PAGE, cursor: pageParam?.cursor, cursor_id: pageParam?.cursor_id }, signal),
    initialPageParam: null as { cursor: number; cursor_id?: string } | null,
    getNextPageParam: (last) => (last.next_cursor === undefined ? undefined : { cursor: last.next_cursor, cursor_id: last.next_cursor_id }),
    // A saved session has no event here.
    staleTime: 30_000,
    enabled: group !== undefined,
  });
  const rows = useMemo(() => list.data?.pages.flatMap((p) => p.sessions.filter((s) => s.aside !== true)) ?? [], [list.data]);
  const { stop, listProps } = useRowRoving(
    useMemo(() => rowIds(rows), [rows]),
    GROUP_ROW,
  );
  const toDays: { label: string; key: string; onClick: () => void } = { label: "Show all work", key: "all", onClick: () => navigate(back) };
  const retry = { label: "Try again", key: "retry", onClick: () => void (groups.failed ? qc.refetchQueries({ queryKey: GROUPS_KEY }) : list.refetch()) };

  if (groups.failed) return <StateCard kind="degraded" title="Cannot read the groups" reason="The daemon did not answer." actions={[retry, toDays]} />;
  if (groups.pending) return <LoadingRows rows={6} rowHeight="var(--wlog-row-h)" label="Loading the group" />;
  if (group === undefined) return <StateCard kind="empty" title="This group is not there any more." actions={[toDays]} />;

  const openAgain = (): void => {
    changeGroup(qc, id, { open: true }).catch((e: unknown) => toast.err(`Not opened: ${groupRefusal(e)}`));
  };
  let body: ReactElement;
  if (list.data === undefined) {
    body =
      list.isError && !(list.error instanceof ApiError && list.error.status === 404) ? (
        <StateCard kind="degraded" title="Cannot read the sessions of this group" reason="The daemon did not answer." actions={[retry]} />
      ) : list.isError ? (
        <StateCard kind="empty" title="This group is not there any more." actions={[toDays]} />
      ) : (
        <LoadingRows rows={6} rowHeight="var(--wlog-row-h)" label="Loading the group" />
      );
  } else if (rows.length === 0 && !list.hasNextPage) {
    body = <StateCard kind="empty" title="No saved session in this group yet." actions={[toDays]} />;
  } else {
    body = (
      <>
        <ul className="kb-wlog__list" {...listProps}>
          <WorklogRows
            rows={rows}
            stop={stop}
            time={startedWords}
            row={(s, here, family) => <Row key={`${s.kb}:${s.session_id}`} s={s} stop={here} from={from} family={family} />}
          />
        </ul>
        {list.hasNextPage ? (
          <button type="button" className="kb-wlog__btn kb-wlog__before" data-testid="worklog-group-more" aria-disabled={list.isFetchingNextPage || undefined} onClick={() => !list.isFetchingNextPage && void list.fetchNextPage()}>
            Show older
          </button>
        ) : null}
      </>
    );
  }
  return (
    <section className="kb-wlog__group" aria-label={`Group ${group.name}`} data-testid="worklog-named" data-group={id}>
      <div className="kb-wlog__head">
        <h2 className="kb-wlog__h2">
          <Icon.Group aria-hidden="true" width={16} height={16} /> <bdi>{group.name}</bdi>
        </h2>
        {closed === undefined ? null : <span className="kb-wlog__sums">closed</span>}
        {closed === undefined || !admitted ? null : (
          <button type="button" className="kb-wlog__btn" data-testid="worklog-group-open" onClick={openAgain}>
            Open again
          </button>
        )}
      </div>
      {project === null ? null : (
        <p className="kb-wlog__quiet">
          Only one project of it is shown. <Link to={whole}>Show the whole group</Link>
        </p>
      )}
      {body}
    </section>
  );
}
