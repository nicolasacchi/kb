// The files of a review at a glance, by folder when there are many: what happened to each, how much, whether it was
// seen and how many comments it has. One stop for Tab, with the arrows inside.

import { useRef, useState, type KeyboardEvent, type ReactElement } from "react";
import { Icon } from "@kb/ui/icons";
import { rovingIndex, rovingStop } from "@kb/ui/rowKeys";
import type { TermChangedFile } from "../../api/generated/TermChangedFile";
import { dirOf } from "../rail/changes/changesModel";
import { STATUS_WORDS } from "./changesApi";
import { countWords, Counts } from "./FileSection";

/** More files than this are listed by folder. */
export const GROUP_FROM = 12;

export interface FileGroup {
  /** Null: the files are not grouped, and each shows its whole path. */
  dir: string | null;
  files: TermChangedFile[];
}

/** The files in their order, by folder when there are many of them in more than one. */
export function groupChanged(files: readonly TermChangedFile[]): FileGroup[] {
  const by = new Map<string, TermChangedFile[]>();
  for (const f of files) {
    const dir = dirOf(f.path.endsWith("/") ? f.path.slice(0, -1) : f.path);
    by.set(dir, [...(by.get(dir) ?? []), f]);
  }
  if (files.length <= GROUP_FROM || by.size < 2) return files.length === 0 ? [] : [{ dir: null, files: [...files] }];
  return [...by].map(([dir, list]) => ({ dir, files: list }));
}

export interface FileListProps {
  files: readonly TermChangedFile[];
  seen: ReadonlySet<string>;
  /** By path. */
  comments: ReadonlyMap<string, number>;
  /** The file whose lines are at the top of the long list. */
  current: string | null;
  onGo: (path: string) => void;
}

export function FileList({ files, seen, comments, current, onGo }: FileListProps): ReactElement {
  const box = useRef<HTMLDivElement>(null);
  const [focused, setFocused] = useState<string | null>(null);
  const groups = groupChanged(files);
  const order = groups.flatMap((g) => g.files.map((f) => f.path));
  const stop = rovingStop(order, focused, current);
  const onKey = (e: KeyboardEvent): void => {
    const path = (e.target as HTMLElement).dataset.goto;
    if (path === undefined || e.ctrlKey || e.metaKey || e.altKey) return;
    const next = rovingIndex(e.key, order.indexOf(path), order.length);
    if (next === null) return;
    e.preventDefault();
    box.current?.querySelectorAll<HTMLElement>("[data-goto]")[next]?.focus();
  };
  return (
    <div className="kb-chgv__list" ref={box} onKeyDown={onKey} data-testid="review-list">
      {groups.map((g) => (
        <div key={g.dir ?? ""} role="group" aria-label={g.dir ?? "Changed files"}>
          {g.dir === null ? null : (
            <p className="kb-chgv__listdir" title={g.dir}>
              {g.dir === "." ? "In the folder itself" : g.dir}
            </p>
          )}
          {g.files.map((f) => {
            const n = comments.get(f.path) ?? 0;
            const isSeen = seen.has(f.path);
            const name = g.dir === null || g.dir === "." ? f.path : f.path.slice(g.dir.length + 1);
            const facts = [STATUS_WORDS[f.status], countWords(f), n === 0 ? "" : n === 1 ? "1 comment" : `${n} comments`, isSeen ? "seen" : ""];
            return (
              <button
                key={f.path}
                type="button"
                className="kb-chgv__row"
                data-testid="review-list-file"
                data-goto={f.path}
                data-seen={isSeen ? "" : undefined}
                aria-current={f.path === current ? "true" : undefined}
                aria-label={[f.path, ...facts.filter((x) => x !== "")].join(", ")}
                title={f.path}
                tabIndex={f.path === stop ? 0 : -1}
                onFocus={() => setFocused(f.path)}
                onClick={() => onGo(f.path)}
              >
                <span className="kb-chgv__tick">{isSeen ? <Icon.Check aria-hidden="true" /> : null}</span>
                <span className="kb-chgv__rowname">{name}</span>
                {n > 0 ? <span className="kb-chgv__n">{n}</span> : null}
                <span className="kb-chgv__status" data-status={f.status}>
                  {STATUS_WORDS[f.status]}
                </span>
                <Counts f={f} />
              </button>
            );
          })}
        </div>
      ))}
    </div>
  );
}
