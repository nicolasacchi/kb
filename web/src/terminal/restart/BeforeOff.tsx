// /terminals/_before-off: the terminals that run now, read once before the machine is switched off. It stops
// nothing and types nothing. Named groups first, then projects; each row keeps the place it had when it was first
// seen, and its state changes where it stands. "Open" goes to the terminal, and Back returns to the same row.

import { useEffect, useMemo, useRef, useState, type ReactElement } from "react";
import { Link, useNavigate, useNavigationType } from "react-router-dom";
import { useQuery } from "@tanstack/react-query";
import { StateCard } from "@kb/ui/StateCard";
import { hasToolMark, ToolMark } from "@kb/ui/ToolMark";
import { useDocumentTitle } from "../../hooks/useDocumentTitle";
import { useIsMobile } from "../../hooks/useIsMobile";
import { useLiveSessions } from "../../hooks/useLiveSessions";
import { useNowTick } from "../../hooks/useNowTick";
import { useDraftTerms } from "../drafts";
import { useFreshPlaces } from "../groups/heldPlaces";
import { useGroups } from "../groups/useGroups";
import { groupHub } from "../hub/hubGroups";
import { RestartRow, RestartRows } from "../hub/RestartRow";
import { buildHubUrl, FROM_HUB_STATE, HUB_PATH } from "../hub/termHub";
import { useSwitchRows } from "../hub/useSwitchRows";
import { useTermMemory } from "../pause/usePause";
import { loadDraft } from "../phone/composerDraft";
import { useTerms } from "../useTerms";
import { BeforeOffDetails } from "./BeforeOffDetails";
import { chipsOf, headOf, holdOrder, lineOf, matches, mayRun, memoryLine, NO_ORDER, offRow, standOf, type Chip, type HeldOrder } from "./beforeOffModel";
import { fetchTyped } from "./typedApi";
import "../../styles/terminalsHub.css";
// Always together and in this order: one without the other reorders the built styles and undoes the phone rules of the hub.
import "../../styles/terminalsHubPhone.css";
import "./beforeOff.css";

/** While the page is in view the input boxes are looked at again this often. */
export const TYPED_AGAIN_MS = 10_000;

// Kept for as long as this page load lives, so Back from a terminal finds the page as it was left.
interface Kept {
  order: HeldOrder;
  open: ReadonlySet<string>;
  /** The filter, and the rows it showed. */
  chip: Chip;
  shown: Set<string>;
  returnTo: string | null;
}
const fresh = (): Kept => ({ order: NO_ORDER, open: new Set(), chip: "all", shown: new Set(), returnTo: null });
let kept: Kept = fresh();

/** For tests: a page load starts from nothing. */
export function resetBeforeOff(): void {
  kept = fresh();
}

export function BeforeOff(): ReactElement {
  // Opened anew it starts anew, in the order of now; only Back finds what was left.
  const way = useNavigationType();
  useState(() => {
    if (way !== "POP") kept = fresh();
  });
  useFreshPlaces(null);
  useGroups();
  useDocumentTitle("Before you switch off");
  const phone = useIsMobile();
  const now = useNowTick();
  const navigate = useNavigate();
  const { isLoading, isError, terms } = useTerms();
  // Who works is the agents' own word: without it a terminal at work would look like one that is not.
  const agents = useLiveSessions();
  const all = useSwitchRows();
  const running = useMemo(() => all.filter(mayRun), [all]);
  const ids = useMemo(() => running.map((r) => r.term.id).sort(), [running]);
  const typed = useQuery({
    queryKey: ["term", "typed", ...ids],
    queryFn: ({ signal }) => fetchTyped(ids, signal),
    enabled: ids.length > 0,
    refetchInterval: TYPED_AGAIN_MS,
    // Nothing is read behind another window: what he sees when he comes back is read again at once.
    staleTime: 0,
    refetchOnWindowFocus: "always",
    gcTime: 0,
    // A terminal that came or went does not turn every answer back to "looking".
    placeholderData: (before) => before,
    retry: false,
  });
  const drafts = useDraftTerms();
  const { mem } = useTermMemory({ poll: true });
  // While the answer for a new set of terminals is on its way, the one before stands, and a new one is "looking".
  // After a read that failed nothing is known: the answer before it may be old.
  const read = {
    done: (typed.data !== undefined && !typed.isPlaceholderData) || typed.isError,
    of: typed.isError || typed.data === undefined ? new Map<string, boolean | null>() : typed.data,
  };
  const rows = running.map((r) => offRow(r, read, { panel: drafts.get(r.term.id) ?? null, message: loadDraft(r.term.id).trim() !== "" }, now));
  const byId = new Map(rows.map((r) => [r.row.term.id, r]));

  const [open, setOpen] = useState<ReadonlySet<string>>(kept.open);
  const toggle = (id: string): void => {
    const next = new Set(open);
    if (!next.delete(id)) next.add(id);
    kept.open = next;
    setOpen(next);
  };

  // What a filter showed stays shown: a row whose state changes does not leave under the reader's eyes.
  const [chip, setChip] = useState<Chip>(kept.chip);
  const choose = (next: Chip): void => {
    kept.chip = next;
    kept.shown = new Set();
    setChip(next);
  };
  for (const r of rows) if (matches(r, chip)) kept.shown.add(r.row.term.id);

  // The first order is the one of agents that are known: it is what the rows then keep.
  const ready = rows.length > 0 && !isLoading && !agents.loading;
  const ordered = holdOrder(kept.order, groupHub(running));
  if (ready) kept.order = ordered.held;
  const groups = ordered.groups
    .map((g) => ({ ...g, live: g.live.filter((r) => kept.shown.has(r.term.id)) }))
    .filter((g) => g.live.length > 0);

  const page = useRef<HTMLElement | null>(null);
  useEffect(() => {
    const back = kept.returnTo;
    if (back === null || !ready) return;
    kept.returnTo = null;
    const rowsOnPage = Array.from(page.current?.querySelectorAll<HTMLElement>('[data-testid="rrow"]') ?? []);
    rowsOnPage.find((el) => el.dataset.term === back)?.querySelector<HTMLElement>('[data-rrow="act"]')?.focus();
  }, [ready]);

  const go = (id: string): void => {
    kept.returnTo = id;
    navigate(buildHubUrl({ id }), { state: FROM_HUB_STATE });
  };

  const head = headOf(rows, isError || agents.error);
  const memory = memoryLine(mem?.mem_available_bytes ?? null, rows);

  return (
    <section ref={page} className={`kb-hub kb-off${phone ? " kb-hub--phone" : ""}`} data-testid="before-off" aria-label="Before you switch off">
      <header className="kb-hub__head">
        <h1 className="kb-hub__title">Before you switch off</h1>
        <Link to={HUB_PATH}>Terminals</Link>
      </header>
      {isLoading || agents.loading ? (
        <StateCard kind="loading" title="Loading terminals" />
      ) : isError && terms.length === 0 ? (
        <StateCard kind="degraded" title="Cannot read the terminal list" reason="kb does not know what runs, so it cannot say what switching off would cost." />
      ) : (
        <>
          <div className="kb-off__head" data-testid="before-off-head">
            <h2>{head.first}</h2>
            {head.costs.map((c, i) => (
              <p key={i} className={`kb-off__cost${c.isNone ? " kb-off__cost--none" : ""}`}>
                {c.text}
              </p>
            ))}
            <p className="kb-off__muted">{memory === null ? head.count : `${head.count} ${memory}`}</p>
          </div>
          {rows.length === 0 ? null : (
            <div className="kb-hub__filters kb-off__chips" role="group" aria-label="Filter terminals">
              {chipsOf(rows, chip).map((c) => (
                <button
                  key={c.id}
                  type="button"
                  className={`kb-hub__chip${chip === c.id ? " is-on" : ""}`}
                  aria-pressed={chip === c.id}
                  onClick={() => choose(c.id)}
                >
                  {c.label} {c.n}
                </button>
              ))}
            </div>
          )}
          <RestartRows>
            {groups.map((g) => (
              <section key={g.key} className="kb-off__group" data-testid="before-off-group">
                <h3 className="kb-hub__group-head">
                  <span dir="auto">{g.project}</span>
                  <span>{g.live.length}</span>
                </h3>
                <ul className="kb-hub__list">
                  {g.live.map((r) => {
                    const off = byId.get(r.term.id);
                    if (off === undefined) return null;
                    const id = r.term.id;
                    return (
                      <RestartRow
                        key={id}
                        termId={id}
                        name={r.title}
                        pinned={r.pinned}
                        tool={r.term.harness}
                        mark={hasToolMark(r.term.harness) ? <ToolMark tool={r.term.harness} /> : undefined}
                        place={g.named === null ? null : r.project}
                        stand={standOf(off, now)}
                        line={lineOf(off)}
                        phone={phone}
                        open={open.has(id)}
                        onToggle={() => toggle(id)}
                        edge="whole"
                        action={{ label: "Open", onPress: () => go(id) }}
                      >
                        <BeforeOffDetails off={off} now={now} />
                      </RestartRow>
                    );
                  })}
                </ul>
              </section>
            ))}
          </RestartRows>
          <p className="kb-off__muted" data-testid="before-off-foot">
            Not coming back: commands that are running, files you sent into a terminal, text in an agent's input box. Sessions outside kb are not listed here.
          </p>
        </>
      )}
    </section>
  );
}
