// WINDOWS: the one button that says what this window is about and changes it: at the head of the left column, and among
// the filters of the Terminals page. Every entry of its list is a link, so Ctrl+click opens a tab of it and Shift+click
// a window. The choice itself is in the address (`scopeHere.ts`).

import { useMemo, type ReactElement } from "react";
import { Icon } from "@kb/ui/icons";
import { Menu, type MenuItem } from "@kb/ui/Menu";
import { useLiveSessions } from "../../hooks/useLiveSessions";
import { useGroups } from "../groups/useGroups";
import { useTermAttention } from "../notify/attention";
import { EVERYTHING, scopeOptions, type ScopeOption } from "./scopeChoices";
import { appScope, scopeKey, useScope, type Scope } from "./scopeHere";
import { buildHubUrl, type HubFilter, type HubRow } from "./termHub";
import { useChooseScope } from "./useChooseScope";
import { useScopeFacts } from "./useScopeFacts";
import "../../styles/scope.css";

function Mark({ scope }: { scope: Scope | null }): ReactElement {
  const Shape = scope === null ? Icon.TerminalHub : "group" in scope ? Icon.Group : Icon.Folder;
  return <Shape aria-hidden="true" width={14} height={14} />;
}

interface Props {
  /** Every terminal. */
  rows: HubRow[];
  /** Those of this window. */
  inside: readonly HubRow[];
  /** The active terminal of the page; null on the Terminals page. */
  currentId: string | null;
  /** The filters of the Terminals page, which stay. */
  filter?: HubFilter;
}

/** An app of one group or project is about that one and no other. */
export const ScopeChoice = (props: Props): ReactElement | null => (appScope() === null ? <Choice {...props} /> : null);

function Choice({ rows, inside, currentId, filter }: Props): ReactElement {
  const scope = useScope();
  const facts = useScopeFacts(scope, inside);
  // What the page has read already: the list does not grow while it is open.
  const { open: groups } = useGroups(false);
  const marks = useTermAttention();
  const { snoozed } = useLiveSessions();
  const choose = useChooseScope(rows, currentId, filter);
  const name = scope === null ? EVERYTHING : (facts.name ?? "Group");
  const now = scopeKey(scope);
  const items = useMemo((): MenuItem[] => {
    const all = scopeOptions(rows, groups, marks, snoozed);
    const entry = (o: ScopeOption): MenuItem => ({
      id: o.key === "" ? "everything" : o.key,
      label: o.name,
      icon: o.key === now ? <Icon.Check aria-hidden="true" width={14} height={14} /> : <Mark scope={o.scope} />,
      href: buildHubUrl({ scope: o.scope, filter }),
      onSelect: () => choose(o.scope),
      ...(o.waits === "" ? {} : { hint: o.waits }),
      attrs: { "data-scope": o.key, ...(o.key === now ? { "aria-current": "true" } : {}) },
      className: "kb-scope__item",
    });
    const part = (heading: string, list: ScopeOption[]): MenuItem[] => (list.length === 0 ? [] : [{ heading }, ...list.map(entry)]);
    return [entry(all.everything), ...part("Groups", all.groups), ...part("Projects", all.projects), { rule: true }, { heading: "Shift+click opens a new window." }];
  }, [rows, groups, marks, snoozed, now, filter, choose]);
  return (
    <span className="kb-scope">
      <Menu
        fixed
        items={items}
        className="kb-scope__list"
        returnFocus="origin"
        surfaceLabel="What this window shows"
        trigger={(ctx) => (
          <button
            ref={ctx.ref}
            id={ctx.triggerId}
            type="button"
            className="kb-scope__btn"
            data-testid="scope-choice"
            data-scope={now}
            aria-label={`This window shows: ${name}`}
            title={`This window shows: ${name}`}
            {...ctx.aria}
            onClick={ctx.toggle}
          >
            <Mark scope={scope} />
            {scope === null ? (
              <>
                <span className="kb-scope__name kb-scope__long">{name}</span>
                <span className="kb-scope__name kb-scope__short">All</span>
              </>
            ) : (
              <span className="kb-scope__name" dir="auto">
                {name}
              </span>
            )}
            <Icon.ChevDown className="kb-scope__chev" aria-hidden="true" width={12} height={12} />
          </button>
        )}
      />
    </span>
  );
}
