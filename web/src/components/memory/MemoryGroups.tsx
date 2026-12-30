// The memories by project: "Every project" first, then the projects, the one with the newest memory first. Each shows
// its newest few and leads to all of them (`?group=`). The chips above lead to one project from anywhere.

import { useLayoutEffect, useRef, useState, type FocusEvent, type KeyboardEvent, type ReactNode } from "react";
import { Link, useNavigate } from "react-router-dom";
import { Menu } from "@kb/ui/Menu";
import { rovingIndex, rovingStop } from "@kb/ui/rowKeys";
import type { RecallHit } from "../../api/client";
import type { MemoryGroup } from "../../api/generated/MemoryGroup";
import { useScrollRestoration } from "../../hooks/useScrollRestoration";
import { groupedNumber } from "../../lib/numberText";
import { pageScroller } from "../../lib/pageScroller";
import { splitChips } from "../../terminal/hub/splitChips";

/** The group of the memories every project gets. */
export const EVERY_PROJECT = "*";

export const groupTitle = (name: string): string => (name === EVERY_PROJECT ? "Every project" : name);

/** "All", then the groups. On a phone they are one line to swipe; on a computer the rest is behind "+N". */
export function MemoryChips({
  names,
  active,
  hrefOf,
  phone,
}: {
  names: string[];
  active: string | null;
  hrefOf: (group: string | null) => string;
  phone: boolean;
}) {
  const navigate = useNavigate();
  const { shown, more } = phone ? { shown: names, more: [] as string[] } : splitChips(names, active);
  const chip = (group: string | null) => (
    <Link
      key={group ?? ""}
      className={`kb-memgrp__chip${group === active ? " is-on" : ""}`}
      to={hrefOf(group)}
      aria-current={group === active ? "page" : undefined}
    >
      {group === null ? "All" : groupTitle(group)}
    </Link>
  );
  return (
    <nav className="kb-memgrp__chips" aria-label="projects" data-testid="memory-chips">
      {chip(null)}
      {shown.map(chip)}
      {more.length > 0 && (
        <Menu
          items={more.map((name) => ({
            id: name,
            label: groupTitle(name),
            onSelect: () => navigate(hrefOf(name)),
          }))}
          surfaceLabel="more projects"
          trigger={(ctx) => (
            <button
              ref={ctx.ref}
              id={ctx.triggerId}
              type="button"
              className="kb-memgrp__chip"
              data-testid="memory-chips-more"
              aria-label={`${more.length} more projects`}
              {...ctx.aria}
              onClick={ctx.toggle}
            >
              +{more.length}
            </button>
          )}
        />
      )}
    </nav>
  );
}

const keyOf = (group: string, h: RecallHit) => `${group}:${h.kb}:${h.id}`;

export default function MemoryGroups({
  groups,
  address,
  hrefOf,
  drawRow,
}: {
  groups: MemoryGroup[];
  /** The full address of the page, which keeps its own place. */
  address: string;
  hrefOf: (group: string | null) => string;
  drawRow: (h: RecallHit, key: string, group: string, isStop: boolean) => ReactNode;
}) {
  // The page may still stand where the view before this one was left. The stored place comes after.
  useLayoutEffect(() => {
    const page = pageScroller();
    if (page && page.scrollTop !== 0) page.scrollTop = 0;
  }, []);
  useScrollRestoration(address);

  // As in the list of one project: one tab stop, and the arrows move between the memories, over the groups.
  const boxRef = useRef<HTMLDivElement | null>(null);
  const [focusKey, setFocusKey] = useState<string | null>(null);
  const keys = groups.flatMap((g) => g.hits.map((h) => keyOf(g.name, h)));
  const stop = rovingStop(keys, focusKey, null);
  const onFocus = (e: FocusEvent<HTMLElement>) => {
    const key = (e.target as HTMLElement).closest<HTMLElement>("[data-row-key]")?.dataset.rowKey;
    if (key) setFocusKey(key);
  };
  const onKeyDown = (e: KeyboardEvent<HTMLElement>) => {
    if (e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
    const target = e.target as HTMLElement;
    if (!target.classList.contains("kb-memrow__title")) return;
    const titles = [...(boxRef.current?.querySelectorAll<HTMLElement>(".kb-memrow__title") ?? [])];
    const next = rovingIndex(e.key, titles.indexOf(target), titles.length);
    if (next === null) return;
    e.preventDefault();
    titles[next].focus();
  };

  return (
    <div ref={boxRef} onFocus={onFocus} onKeyDown={onKeyDown} data-testid="memory-groups">
      {groups.map((g) => (
        <section key={g.name} className="kb-memgrp" aria-label={groupTitle(g.name)} data-testid="memory-group">
          <h2 className="kb-memgrp__name">{groupTitle(g.name)}</h2>
          {g.hits.map((h) => {
            const key = keyOf(g.name, h);
            return drawRow(h, key, g.name, key === stop);
          })}
          {g.total > g.hits.length && (
            <Link className="kb-mempage__more" to={hrefOf(g.name)} aria-label={`Show all ${g.total} of ${groupTitle(g.name)}`}>
              Show all {groupedNumber(g.total)}
            </Link>
          )}
        </section>
      ))}
    </div>
  );
}
