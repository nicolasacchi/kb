import { useState } from "react";
import { Link } from "react-router-dom";
import type { FoundPost } from "../../api/generated/FoundPost";
import { useFoundDoor } from "../../hooks/useFoundDoor";
import { plainDay } from "../../lib/library";
import { postKind, postState } from "../../lib/searchParts";
import { launchHarnessLabel } from "../../lib/termLaunch";
import Marked from "./Marked";

const upper = (s: string): string => s.charAt(0).toUpperCase() + s.slice(1);

// One post that was found on a board: its line, the place the words are in when that is not the line, one quiet line.
// It opens its board at the post. A post its board does not draw (closed, dropped, archived) has no such place, so it
// unfolds here and shows all it says, and what became of it.
export default function BoardCard({
  post: p,
  query,
  nowMs,
  tabStop = true,
  onOpen,
}: {
  post: FoundPost;
  query: string;
  nowMs: number;
  tabStop?: boolean;
  onOpen?: () => void;
}) {
  const door = useFoundDoor(query);
  const [open, setOpen] = useState(false);
  // The words as this post writes them: they can differ from the question in accents and endings.
  const words = p.words.join(" ") || query;
  const who = p.who.origin === "human" ? "you" : launchHarnessLabel(p.who.harness);
  const state = postState(p);
  const facts = [p.board, who, postKind(p.kind), plainDay(p.at, nowMs)].filter(Boolean);
  const line = <Marked text={p.line} query={words} />;
  const tab = tabStop ? undefined : -1;
  const whole: [string, string | undefined][] = [
    ["", p.body],
    ["What failed", p.failed],
    ["Given up because", p.abandoned],
    ["About", p.about?.line],
    [state === "" ? "Then" : upper(state), p.ended?.line],
  ];
  const said = whole.filter(([, text]) => text);
  return (
    <article className="kb-search-card" data-testid="search-post">
      <h3 className="kb-search-card__title" dir="auto">
        {p.open_at === undefined ? (
          <button
            type="button"
            className="kb-search-card__link"
            aria-expanded={open}
            tabIndex={tab}
            onClick={() => {
              if (!open) onOpen?.();
              setOpen(!open);
            }}
          >
            {line}
          </button>
        ) : (
          <Link
            to={`/slates/${encodeURIComponent(p.board)}?post=${p.open_at}`}
            state={door("").state}
            className="kb-search-card__link"
            aria-label={`Open the post ${p.line}`}
            tabIndex={tab}
            onClick={onOpen}
          >
            {line}
          </Link>
        )}
      </h3>
      {p.extract && p.extract.part !== "line" && !open && (
        <p className="kb-search-card__snippet" dir="auto">
          <Marked text={p.extract.text} query={words} />
        </p>
      )}
      <p className="kb-search-card__facts">
        {facts.map((f, i) => (
          <span key={i}>{f}</span>
        ))}
        {state && <strong className="kb-search-card__state">{state}</strong>}
      </p>
      {open && (
        <div className="kb-search-card__whole" dir="auto">
          {said.map(([name, text]) => (
            <p key={name}>
              {name && <strong>{name}: </strong>}
              <Marked text={text ?? ""} query={words} />
            </p>
          ))}
          {said.length === 0 && <p>The post says nothing more.</p>}
        </div>
      )}
    </article>
  );
}
