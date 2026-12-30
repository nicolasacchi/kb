import { Link } from "react-router-dom";
import { useFoundDoor } from "../../hooks/useFoundDoor";
import type { Thing } from "../../hooks/useWideSearch";
import { artifactHref } from "../../lib/artifactHref";
import { plainDay } from "../../lib/library";
import { sessionTurnUrl } from "../../lib/sessionsUrl";
import { launchHarnessLabel } from "../../lib/termLaunch";
import { buildHubUrl } from "../../terminal/hub/termHub";

/** The page of a thing that was pasted, at the place its link named. */
export function thingHref({ thing: t, path }: Thing): string {
  switch (t.kind) {
    case "terminal":
      return buildHubUrl({ id: t.id });
    case "conversation":
      return sessionTurnUrl(t.id, t.place ?? null);
    case "post":
      return `/slates/${encodeURIComponent(t.board ?? "")}?post=${encodeURIComponent(t.id)}`;
    default:
      return artifactHref(t.kb ?? "", path ?? "", { sec: t.place });
  }
}

const NAMES: Readonly<Record<Thing["thing"]["kind"], string>> = {
  terminal: "terminal",
  conversation: "conversation",
  document: "document",
  memory: "memory",
  post: "post",
};

// What was pasted, as one row that opens it: "Open: conversation “…”", then its tool or its corpus and its day.
export default function OpenCard({
  thing,
  query,
  nowMs,
  tabStop = true,
}: {
  thing: Thing;
  query: string;
  nowMs: number;
  tabStop?: boolean;
}) {
  const t = thing.thing;
  const door = useFoundDoor(query);
  const facts = [
    t.board ?? (t.kind === "document" || t.kind === "memory" ? t.kb : t.project),
    t.tool && launchHarnessLabel(t.tool),
    plainDay(t.at_unix, nowMs),
    t.parent && "a helper",
  ].filter(Boolean);
  return (
    <article className="kb-search-card" data-testid="search-open">
      <h3 className="kb-search-card__title">
        <Link to={thingHref(thing)} state={door("").state} className="kb-search-card__link" tabIndex={tabStop ? undefined : -1}>
          Open: {NAMES[t.kind] ?? t.kind} “{t.title}”
        </Link>
      </h3>
      <p className="kb-search-card__facts">
        {facts.map((f, i) => (
          <span key={i}>{f}</span>
        ))}
      </p>
    </article>
  );
}
