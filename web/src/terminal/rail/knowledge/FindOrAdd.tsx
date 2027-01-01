// KNOW2 - the field of the Knowledge tab and what it finds. It asks what an agent of this project would be given;
// "Search every project" drops that. The results take the place of the lists and stand still while he reads: a row
// that changes changes in its place.

import { useMemo, useRef, type KeyboardEvent, type ReactElement, type RefObject } from "react";
import { Icon } from "@kb/ui/icons";
import { useKbs } from "../../../hooks/useKbs";
import { ShortList } from "../shared/ShortList";
import { useDesk } from "./desk";
import { findScope } from "./knowledgeApi";
import { fromHit, memKey, type Memory } from "./knowledgeRows";
import { MemoryItem } from "./MemoryItem";
import { useFindMemories } from "./useKnowledge";

/** From so many letters on it searches. */
const LEAST = 2;
/** What is searched for a text in the field; "" for none. */
export const queryOf = (text: string): string => (text.trim().length >= LEAST ? text.trim() : "");

export function FindField({ text, onText, onClear, input }: { text: string; onText: (text: string) => void; onClear: () => void; input: RefObject<HTMLInputElement | null> }): ReactElement {
  const onKey = (e: KeyboardEvent): void => {
    if (e.key !== "Escape" || text === "") return;
    e.preventDefault();
    e.stopPropagation();
    onClear();
  };
  return (
    <div className="kb-know__find" role="search">
      {/* Not `type="search"`: the browser would draw a second cross. */}
      <input ref={input} type="text" enterKeyHint="search" autoComplete="off" className="kb-panel__field" data-testid="kn-find" aria-label="Find or add a memory" placeholder="Find or add a memory" value={text} onChange={(e) => onText(e.target.value)} onKeyDown={onKey} />
      {text === "" ? null : (
        <button type="button" className="kb-rlist__act" data-act="clear" aria-label="Clear" title="Clear" onClick={onClear}>
          <Icon.X aria-hidden="true" />
        </button>
      )}
    </div>
  );
}

/** The rows in the order they had when the answer to `token` came. `rows` undefined: the answer is not there yet, and the rows before it stay. */
export function useHeldRows<T>(token: string, rows: readonly T[] | undefined, keyOf: (row: T) => string): readonly T[] | undefined {
  const held = useRef<{ token: string; order: readonly string[]; last: ReadonlyMap<string, T> } | null>(null);
  if (rows !== undefined) {
    const now = new Map(rows.map((r) => [keyOf(r), r]));
    const was = held.current;
    held.current = was === null || was.token !== token || was.order.length === 0 ? { token, order: [...now.keys()], last: now } : { ...was, last: new Map([...was.last, ...now]) };
  }
  const kept = held.current;
  return kept?.order.flatMap((k) => kept.last.get(k) ?? []);
}

/** `top`: what he saved from this very search, over what is found. */
export function Found({ q, every, ready, top, onEvery, onSave }: { q: string; every: boolean; ready: boolean; top: readonly Memory[]; onEvery: () => void; onSave: () => void }): ReactElement {
  const desk = useDesk();
  const kbs = useKbs();
  const list = Array.isArray(kbs.data) ? kbs.data : null;
  const scope = useMemo(() => (kbs.isPending || !ready ? undefined : findScope(list, desk.project, every)), [kbs.isPending, ready, list, desk.project, every]);
  const found = useFindMemories(q, scope);
  const answer = found.isPlaceholderData ? undefined : found.data;
  const asOf = found.dataUpdatedAt;
  const hits = useMemo(() => answer?.hits.map((h) => fromHit(h, list ?? [], asOf)), [answer, list, asOf]);
  const token = `${every ? "every" : "here"} ${q}`;
  const held = useHeldRows<Memory>(token, hits, memKey);
  const rows = useMemo(() => {
    const mine = new Set(top.map(memKey));
    return [...top, ...(held ?? []).filter((m) => !mine.has(memKey(m)) && !desk.takenBack.has(memKey(m)))];
  }, [top, desk.takenBack, held]);

  const place = desk.project === null || every ? "" : ` in ${desk.project}`;
  return (
    <div className="kb-rlist__list" data-testid="kn-found" aria-busy={found.isFetching || undefined}>
      {found.isError && answer === undefined ? (
        <p className="kb-know__line" role="alert">
          <span>Could not search.</span>
          <button type="button" className="kb-panel__btn kb-panel__btn--quiet" data-act="again" onClick={() => void found.refetch()}>
            Try again
          </button>
        </p>
      ) : held === undefined || (answer === undefined && rows.length === 0) ? (
        <p className="kb-rlist__empty">Searching</p>
      ) : rows.length === 0 ? (
        <p className="kb-rlist__empty">Nothing found{place}.</p>
      ) : null}
      {rows.length === 0 ? null : (
        <ShortList key={token} items={rows} keyOf={memKey} testId="kn-results">
          {(m) => <MemoryItem m={m} asOf={asOf} />}
        </ShortList>
      )}
      {answer?.degraded?.length ? <p className="kb-know__note">Some memories could not be searched.</p> : null}
      <div className="kb-know__ends">
        {every || desk.project === null ? null : (
          <button type="button" className="kb-panel__btn" data-act="every" onClick={onEvery}>
            Search every project
          </button>
        )}
        <button type="button" className="kb-panel__btn" data-act="new" onClick={onSave}>
          Save this as a memory
        </button>
      </div>
    </div>
  );
}
